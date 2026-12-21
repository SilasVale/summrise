import { useRef, type KeyboardEvent, type ReactNode } from "react";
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
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const tabs = props.tabs;
  const panelId = tabs ? `d-page-panel-${props.page}` : undefined;
  const tabId = (key: string) => `d-page-tab-${props.page}-${key}`;
  const selectTab = (key: string) => {
    // Keep the roving tab focus on the tab the operator just moved to. `onSelect` owns the route
    // change; the buttons themselves stay mounted, so focusing here survives the re-render.
    tabs?.onSelect(key);
    tabRefs.current[key]?.focus();
  };
  const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (!tabs || tabs.items.length === 0) return;
    let next = index;
    if (event.key === "ArrowRight") next = (index + 1) % tabs.items.length;
    else if (event.key === "ArrowLeft") next = (index - 1 + tabs.items.length) % tabs.items.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = tabs.items.length - 1;
    else return;
    event.preventDefault();
    const target = tabs.items[next];
    if (target !== undefined) selectTab(target.key);
  };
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
      {tabs && (
        <div className="d-page-tabs" role="tablist" aria-label={tabs.label} data-lf-page-tabs="true">
          {tabs.items.map((item, index) => {
            const on = tabs.active === item.key;
            return (
              <button
                key={item.key}
                ref={(node) => {
                  tabRefs.current[item.key] = node;
                }}
                id={tabId(item.key)}
                type="button"
                role="tab"
                aria-selected={on}
                aria-controls={panelId}
                tabIndex={on ? 0 : -1}
                className={"d-page-tab" + (on ? " on" : "")}
                data-lf-page-tab={item.key}
                onClick={() => tabs.onSelect(item.key)}
                onKeyDown={(event) => onTabKeyDown(event, index)}
              >
                {item.label}
                {item.count !== undefined && <span className="n">{item.count}</span>}
              </button>
            );
          })}
        </div>
      )}
      <div
        className="d-page-body"
        data-lf-page-body={props.page}
        id={panelId}
        role={tabs ? "tabpanel" : undefined}
        aria-labelledby={tabs ? tabId(tabs.active) : undefined}
        tabIndex={tabs ? 0 : undefined}
      >
        {props.children}
      </div>
    </div>
  );
}
