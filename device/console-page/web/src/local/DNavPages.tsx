import type { ReactNode } from "react";
import { useTr } from "./locale";

/**
 * The navigation redesign's page shell: one header, optional tab row and the inline page body.
 * Pages render under the same persistent topbar and rail as the AI workbench; none of them is a
 * sheet. The workbench itself has no page header (its ops column owns the title).
 */
export type DPageKey = "machine" | "group" | "access";

export type DPageTabItem = {
  key: string;
  label: string;
  count?: number;
};

export type DPageTabRow = {
  label: string;
  active: string;
  items: readonly DPageTabItem[];
  onSelect: (key: string) => void;
};

function BackArrow() {
  return (
    <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
      <path d="M19 12H5M11 6l-6 6 6 6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function DPageShell(props: {
  page: DPageKey;
  eyebrow: string;
  title: string;
  description: string;
  pendingCount?: number;
  onPending?: () => void;
  actions?: ReactNode;
  onBack: () => void;
  tabs?: DPageTabRow;
  children: ReactNode;
}) {
  const tr = useTr();
  const pending = props.pendingCount ?? 0;
  return (
    <div className="d-page" data-lf-page={props.page}>
      <header className="d-page-head">
        <div className="d-page-head-main">
          <div className="d-page-eyebrow" data-lf-page-eyebrow="true">
            <i aria-hidden="true" />
            {props.eyebrow}
          </div>
          <h1>{props.title}</h1>
          <p className="d-page-desc">{props.description}</p>
        </div>
        <div className="d-page-actions">
          {props.actions}
          {pending > 0 && props.onPending && (
            <button type="button" className="d-page-pending" data-lf-page-pending="true" onClick={props.onPending}>
              <i aria-hidden="true" />
              {tr(`等待确认 ${pending}`, `Awaiting approval ${pending}`)}
            </button>
          )}
          <button type="button" className="d-page-back" data-lf-page-back="true" onClick={props.onBack}>
            <BackArrow />
            {tr("返回 AI 工作台", "Back to AI workbench")}
          </button>
        </div>
      </header>
      {props.tabs && (
        <div className="d-page-tabs" role="tablist" aria-label={props.tabs.label} data-lf-page-tabs="true">
          {props.tabs.items.map((item) => {
            const on = props.tabs!.active === item.key;
            return (
              <button
                key={item.key}
                type="button"
                role="tab"
                aria-selected={on}
                className={"d-page-tab" + (on ? " on" : "")}
                data-lf-page-tab={item.key}
                onClick={() => props.tabs!.onSelect(item.key)}
              >
                {item.label}
                {item.count !== undefined && <span className="n">{item.count}</span>}
              </button>
            );
          })}
        </div>
      )}
      <div className="d-page-body" data-lf-page-body={props.page}>
        {props.children}
      </div>
    </div>
  );
}
