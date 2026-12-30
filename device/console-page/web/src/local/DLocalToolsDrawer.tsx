import {
  useEffect,
  useId,
  useRef,
  type JSX,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode
} from "react";
import type { DLocalTool } from "./DWorkbench";
import { useTr } from "./locale";
import "./dLocalToolsDrawer.css";

export type { DLocalTool };

/**
 * The workbench's local-tools drawer (navigation redesign §3.8): a right-side overlay for manual
 * Terminal/Files/Runs/Screen work that leaves the task stage and its windows running behind it.
 * The component owns the dialog chrome and behavior; the caller owns the tab state and passes the
 * active tab's node as `children`, so switching tabs never remounts the drawer or interrupts a task.
 */
export type DLocalToolsDrawerProps = {
  handedOver: boolean;
  activeTab: DLocalTool;
  onSelectTab: (tab: DLocalTool) => void;
  onClose: () => void;
  /** Number of local runs when known, for the Runs tab count. */
  runsCount?: number | null;
  /** Body for the active tab (terminal/files/runs/screen nodes). */
  children: ReactNode;
  /** Optional element to restore focus to; fallback is the previously focused element at mount. */
  returnFocusTo?: HTMLElement | null;
};

const TABS: readonly DLocalTool[] = ["terminal", "files", "runs", "screen"];
const HANDED_OVER_TABS: readonly DLocalTool[] = ["files", "runs", "screen"];
const TAB_LABELS: Record<DLocalTool, readonly [zh: string, en: string]> = {
  terminal: ["终端", "Terminal"],
  files: ["文件", "Files"],
  runs: ["运行", "Runs"],
  screen: ["屏幕", "Screen"]
};

/** Native sequential targets; unavailable branches, disabled controls and roving -1 tabs drop out. */
const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button",
  "input",
  "select",
  "textarea",
  "summary",
  "[tabindex]"
].join(", ");

function focusableIn(root: HTMLElement | null): HTMLElement[] {
  if (root === null) return [];
  const view = root.ownerDocument.defaultView;
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter((element) => {
    if (element.tabIndex < 0) return false;
    if (element.matches(":disabled, [hidden], [aria-hidden='true'], input[type='hidden']")) return false;
    if (element.closest("[hidden], [inert], [aria-hidden='true']")) return false;
    if (view !== null) {
      const style = view.getComputedStyle(element);
      if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") return false;
    }
    return true;
  });
}

function ToolTabIcon({ tab }: { tab: DLocalTool }) {
  switch (tab) {
    case "terminal":
      return (
        <svg className="d-local-tools-tab-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true" focusable="false">
          <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
          <path d="M7 9.5l3 2.5-3 2.5M12.5 14.5H17" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "files":
      return (
        <svg className="d-local-tools-tab-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true" focusable="false">
          <path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" strokeLinejoin="round" />
        </svg>
      );
    case "runs":
      return (
        <svg className="d-local-tools-tab-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" focusable="false">
          <path d="M8 5.5v13l11-6.5z" />
        </svg>
      );
    case "screen":
      return (
        <svg className="d-local-tools-tab-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true" focusable="false">
          <rect x="3.5" y="4.5" width="17" height="12" rx="2" />
          <path d="M9 20h6M12 16.5V20" strokeLinecap="round" />
        </svg>
      );
  }
}

function InfoGlyph() {
  return (
    <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true" focusable="false">
      <circle cx="8" cy="8" r="6.25" />
      <path d="M8 7.3v3.3M8 5.1v.2" strokeLinecap="round" />
    </svg>
  );
}

function CloseGlyph() {
  return (
    <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true" focusable="false">
      <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" strokeLinecap="round" />
    </svg>
  );
}

export function DLocalToolsDrawer(props: DLocalToolsDrawerProps): JSX.Element {
  const { handedOver, activeTab, onSelectTab, onClose, runsCount, children, returnFocusTo } = props;
  const tr = useTr();
  const id = useId();
  const titleId = `${id}-title`;
  const noteId = `${id}-note`;
  const panelId = `${id}-panel`;
  const tabId = (tab: DLocalTool) => `${id}-tab-${tab}`;

  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const tabRefs = useRef<Partial<Record<DLocalTool, HTMLButtonElement | null>>>({});
  const openerRef = useRef<HTMLElement | null>(null);
  const returnFocusRef = useRef<HTMLElement | null>(returnFocusTo ?? null);
  returnFocusRef.current = returnFocusTo ?? returnFocusRef.current;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const tabs = handedOver ? HANDED_OVER_TABS : TABS;
  // A handed-over task cannot use Terminal. Treat Files as selected immediately so the first paint
  // never shows a hidden, unselected tab or the terminal body; the effect below moves the caller.
  const redirecting = handedOver && activeTab === "terminal";
  const effectiveTab: DLocalTool = redirecting ? "files" : activeTab;
  const runsNumber = typeof runsCount === "number" && Number.isFinite(runsCount) ? runsCount : null;

  // Restore focus to the caller's named element, else the opener captured at mount. A named
  // element that has since left the document falls back to the opener instead of dropping focus.
  useEffect(() => {
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body && !dialogRef.current?.contains(active)) {
      openerRef.current = active;
    }
    return () => {
      const preferred = returnFocusRef.current;
      const target = preferred !== null && preferred.isConnected ? preferred : openerRef.current;
      if (target !== null && target.isConnected) target.focus();
    };
  }, []);

  // Start keyboard users on the active tab. A later tab switch keeps focus where the operator put
  // it, whether that is the tab itself or a control inside the body.
  useEffect(() => {
    if (dialogRef.current?.contains(document.activeElement)) return;
    const target = tabRefs.current[effectiveTab] ?? closeRef.current ?? dialogRef.current;
    target?.focus();
  }, [effectiveTab]);

  // Handed-over tasks hide Terminal: move the selection to Files once, without a render loop.
  const redirectedRef = useRef(false);
  useEffect(() => {
    if (!redirecting) {
      redirectedRef.current = false;
      return;
    }
    if (redirectedRef.current) return;
    redirectedRef.current = true;
    onSelectTab("files");
  }, [redirecting, onSelectTab]);

  // Capture phase: the drawer owns Escape even while a terminal textarea has focus, and Tab wraps
  // at the dialog's edges instead of escaping into the workbench.
  useEffect(() => {
    // A dialog opened from inside the drawer (the Files discard question) is the top dialog: it
    // owns Escape and Tab. The drawer must not swallow Escape and close the whole overlay first,
    // nor wrap Tab inside itself while the modal's own focus trap is active.
    const otherDialogOpen = (): boolean => {
      const own = dialogRef.current;
      if (own === null) return false;
      return Array.from(document.querySelectorAll<HTMLElement>('[role="dialog"]')).some(
        (dialog) => dialog !== own && !own.contains(dialog)
      );
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (otherDialogOpen()) return;
      if (event.key === "Escape" || event.key === "Esc") {
        if (event.defaultPrevented) return;
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const dialog = dialogRef.current;
      if (dialog === null) return;
      const items = focusableIn(dialog);
      if (items.length === 0) {
        event.preventDefault();
        dialog.focus();
        return;
      }
      const first = items[0]!;
      const last = items[items.length - 1]!;
      const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      if (active === null || !dialog.contains(active)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (!items.includes(active)) {
        // The dialog itself or a roving -1 tab that has not become active yet: move to the next
        // sequential target in DOM order, wrapping at the ends.
        event.preventDefault();
        if (active === dialog) {
          (event.shiftKey ? last : first).focus();
          return;
        }
        const previous = [...items]
          .reverse()
          .find((item) => (active.compareDocumentPosition(item) & Node.DOCUMENT_POSITION_PRECEDING) !== 0);
        const next = items.find(
          (item) => (active.compareDocumentPosition(item) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
        );
        (event.shiftKey ? (previous ?? last) : (next ?? first)).focus();
        return;
      }
      if (event.shiftKey) {
        if (active === first) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", handleKeyDown, true);
    return () => document.removeEventListener("keydown", handleKeyDown, true);
  }, []);

  const onTabKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    let nextIndex: number;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % tabs.length;
    else if (event.key === "ArrowLeft") nextIndex = (index - 1 + tabs.length) % tabs.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = tabs.length - 1;
    else return;
    event.preventDefault();
    const next = tabs[nextIndex];
    if (next === undefined) return;
    if (next !== effectiveTab) onSelectTab(next);
    tabRefs.current[next]?.focus();
  };

  return (
    <div
      className="d-sheet-backdrop d-local-tools-backdrop"
      data-lf-local-tools="true"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="d-sheet d-local-tools-sheet d-local-tools-drawer"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={noteId}
        tabIndex={-1}
        data-lf-local-tools-drawer="true"
      >
        <header className="d-local-tools-head">
          <div className="d-local-tools-top">
            <div className="d-local-tools-heading">
              <p className="d-local-tools-eyebrow" data-lf-local-tools-eyebrow="true">
                {tr("当前机器 · 手动操作", "This machine · manual actions")}
              </p>
              <h2 id={titleId} className="d-local-tools-title" data-lf-local-tools-title="true">
                {tr("本机工具", "Local tools")}
              </h2>
            </div>
            <button
              ref={closeRef}
              type="button"
              className="d-sheet-close d-local-tools-close"
              data-lf-local-tools-close="true"
              aria-label={tr("关闭本机工具", "Close local tools")}
              onClick={onClose}
            >
              <CloseGlyph />
            </button>
          </div>
          <div className="d-local-tools-bar">
            <div
              className="d-local-tools-tabs"
              role="tablist"
              aria-label={tr("本机工具", "Local tools")}
              data-lf-local-tools-tabs="true"
            >
              {tabs.map((tab, index) => {
                const selected = tab === effectiveTab;
                const [labelZh, labelEn] = TAB_LABELS[tab];
                return (
                  <button
                    key={tab}
                    ref={(node) => {
                      tabRefs.current[tab] = node;
                    }}
                    id={tabId(tab)}
                    type="button"
                    role="tab"
                    aria-selected={selected}
                    aria-controls={panelId}
                    tabIndex={selected ? 0 : -1}
                    className={"d-local-tool-tab" + (selected ? " on" : "")}
                    data-lf-local-tools-tab={tab}
                    onClick={() => onSelectTab(tab)}
                    onKeyDown={(event) => onTabKeyDown(event, index)}
                  >
                    <ToolTabIcon tab={tab} />
                    <span className="d-local-tools-tab-label">
                      {tr(labelZh, labelEn)}
                      {tab === "runs" && runsNumber !== null && (
                        <>
                          {" "}
                          <span className="d-local-tools-tab-count" data-lf-local-tools-runs-count="true">
                            {runsNumber}
                          </span>
                        </>
                      )}
                    </span>
                  </button>
                );
              })}
            </div>
            <p className="d-local-tools-note" id={noteId} data-lf-local-tools-note="true">
              <InfoGlyph />
              <span>
                {handedOver
                  ? tr(
                      "任务的终端窗口已接手为本机终端；这里提供文件、运行和屏幕。",
                      "The task's Terminal window is now the local terminal; Files, Runs and Screen are available here."
                    )
                  : tr(
                      "任务继续运行，这里的操作不会加入任务舞台",
                      "The task keeps running; actions here never join the task stage."
                    )}
              </span>
            </p>
          </div>
        </header>
        <div
          className="d-sheet-body d-local-tools-body"
          id={panelId}
          role="tabpanel"
          aria-labelledby={tabId(effectiveTab)}
          data-lf-local-tools-body={effectiveTab}
        >
          {children}
        </div>
        <footer className="d-local-tools-foot" data-lf-local-tools-foot="true">
          <p className="d-local-tools-foot-note" data-lf-local-tools-foot-note="true">
            {tr(
              "提示：文件、终端与运行都是本机工具；任务里的观测内容只属于该任务，不会写进这里的历史。",
              "Note: Files, Terminal and Runs are local tools; a task's observed content belongs only to that task and never enters this history."
            )}
          </p>
          <p className="d-local-tools-foot-keys" data-lf-local-tools-foot-keys="true"><kbd>Esc</kbd>{" "}{tr("关闭 · 切换标签不会中断任务 · 交接后终端不可用", "to close · switching tabs never interrupts the task · Terminal is unavailable after handover")}</p>
        </footer>
      </div>
    </div>
  );
}
