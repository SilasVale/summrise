/**
 * The 2026-12-27 settings surface: one inline page with four tabs — AI 接入 / 更新与回滚 /
 * 设备与群组 / 高级. It replaces the old 本机 / 群组 / 接入与策略 rail destinations; each tab
 * renders existing functionality (DInviteAccess, DUpdateRollback, machine/group pages, the
 * machine tools page and token list). No approval policy editor, no pending pill, no back
 * button: the rail switches between 工作台 and 设置.
 */
import { useRef, type KeyboardEvent, type ReactNode } from "react";
import { useTr } from "./locale";
import { SETTINGS_TABS, SETTINGS_TAB_LABELS, type SettingsTab } from "../localRoutes";

export type DSettingsProps = {
  tab: SettingsTab;
  onTab: (tab: SettingsTab) => void;
  access: ReactNode;
  update: ReactNode;
  devices: ReactNode;
  advanced: ReactNode;
};

export function DSettings(props: DSettingsProps) {
  const tr = useTr();
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const tabs = SETTINGS_TABS;
  const tabId = (key: string) => `d-settings-tab-${key}`;
  const panelId = `d-settings-panel-${props.tab}`;
  const selectTab = (key: SettingsTab) => {
    props.onTab(key);
    tabRefs.current[key]?.focus();
  };
  const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    let next = index;
    if (event.key === "ArrowRight") next = (index + 1) % tabs.length;
    else if (event.key === "ArrowLeft") next = (index - 1 + tabs.length) % tabs.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = tabs.length - 1;
    else return;
    event.preventDefault();
    const target = tabs[next];
    if (target !== undefined) selectTab(target);
  };
  const labelOf = (tab: SettingsTab): string => {
    switch (tab) {
      case "access":
        return tr("AI 接入", "AI access");
      case "update":
        return tr("更新与回滚", "Update & rollback");
      case "devices":
        return tr("设备与群组", "Devices & groups");
      default:
        return tr("高级", "Advanced");
    }
  };
  const content =
    props.tab === "access" ? props.access : props.tab === "update" ? props.update : props.tab === "devices" ? props.devices : props.advanced;
  return (
    <main className="d-page-main ds-main" id="main" tabIndex={-1} data-lf-main="true" data-lf-page="settings" data-lf-settings="true" data-lf-settings-tab-active={props.tab}>
      <div className="ds-wrap">
        <header className="ds-head">
          <div>
            <p className="dh-eyebrow">{tr("本机 · 页面设置", "This machine · page settings")}</p>
            <h1>{tr("设置", "Settings")}</h1>
            <p className="ds-lede">
              {tr(
                "接入 AI 客户端、更新与回滚、设备与群组；工具目录、插件、内存和进程等高级选项都收在这里。",
                "Connect AI clients, update and roll back, manage devices and groups; tools, plugins, memory and processes live here too."
              )}
            </p>
          </div>
        </header>
        <div className="ds-tabs" role="tablist" aria-label={tr("设置页签", "Settings tabs")} data-lf-settings-tabs="true">
          {tabs.map((tab, index) => {
            const on = props.tab === tab;
            return (
              <button
                key={tab}
                ref={(node) => {
                  tabRefs.current[tab] = node;
                }}
                id={tabId(tab)}
                type="button"
                role="tab"
                aria-selected={on}
                aria-controls={on ? panelId : undefined}
                tabIndex={on ? 0 : -1}
                className={"ds-tab" + (on ? " on" : "")}
                data-lf-settings-tab={tab}
                title={SETTINGS_TAB_LABELS[tab]}
                onClick={() => props.onTab(tab)}
                onKeyDown={(event) => onTabKeyDown(event, index)}
              >
                {labelOf(tab)}
              </button>
            );
          })}
        </div>
        <div
          className="ds-panel"
          id={panelId}
          role="tabpanel"
          aria-labelledby={tabId(props.tab)}
          data-lf-settings-panel={props.tab}
          tabIndex={0}
        >
          {content}
        </div>
      </div>
    </main>
  );
}

export default DSettings;
