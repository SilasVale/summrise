/**
 * The 2026-12-27 two-destination shell: one 56px topbar (brand, machine selector, status, language)
 * and one 68px labelled rail with 工作台 and 设置 only. No pending pill, task picker, avatar menu or
 * page-level pause/approval controls. The old four-destination DTopbar/DRail remain in DWorkbench
 * for the retained 2.2.14 components/tests but are not mounted by the product page.
 */
import type { ReactNode } from "react";
import logoUrl from "../logo.svg";
import { useLocale, useTr } from "./locale";
import type { HomeStatus } from "./dHomeModel";

export type DShellMachineOption = { key: string; name: string; online: boolean; remote: boolean };

export type DShellProps = {
  active: "home" | "settings";
  machineOptions: readonly DShellMachineOption[];
  machineKey: string;
  onSelectMachine: (key: string) => void;
  status: HomeStatus;
  groupState: string;
  onHome: () => void;
  onSettings: () => void;
  children: ReactNode;
};

function IconWorkbench() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <rect x="3" y="4" width="18" height="13" rx="2.2" />
      <path d="M8 21h8M12 17v4" strokeLinecap="round" />
    </svg>
  );
}

function IconSettings() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
      <path d="M4 6h16M4 12h16M4 18h16" />
      <circle cx="9" cy="6" r="2.2" fill="currentColor" stroke="none" />
      <circle cx="15" cy="12" r="2.2" fill="currentColor" stroke="none" />
      <circle cx="8" cy="18" r="2.2" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function DShell(props: DShellProps) {
  const tr = useTr();
  const [locale, setLocale] = useLocale();
  const { status } = props;
  const current = props.machineOptions.find((option) => option.key === props.machineKey) ?? props.machineOptions[0];
  const machineLabel = current === undefined ? tr("本机", "This machine") : current.name;
  return (
    <>
      <header className="topbar dh-topbar" data-lf-topbar="true" data-lf-home-topbar="true" data-lf-group-state={props.groupState}>
        <div className="tl">
          <button type="button" className="d-brand" data-lf-brand="true" aria-label="Summrise" title="Summrise" onClick={props.onHome}>
            <span className="tmark smarktile">
              <img className="smark" src={logoUrl} alt="" width={26} height={26} />
            </span>
            <span className="ds">Summrise</span>
          </button>
          <span className="vsep" aria-hidden="true" />
          <div className="dh-machine-wrap">
            <span className="dh-machine-kicker" data-lf-machine-kicker="true">
              {current?.remote === true ? tr("群组", "Group") : tr("本机", "This machine")}
            </span>
            <span className="dh-machine-text" data-lf-machine-text="true" aria-hidden="true">
              {machineLabel}
            </span>
            <select
              className="dh-machine-select"
              data-lf-machine-selector="true"
              aria-label={tr("选择机器", "Select machine")}
              title={tr("切换机器", "Switch machine")}
              value={props.machineKey}
              onChange={(event) => props.onSelectMachine(event.target.value)}
            >
              {props.machineOptions.map((option) => (
                <option key={option.key} value={option.key}>
                  {option.name}
                  {option.remote ? tr(" · 群组", " · Group") : ""}
                </option>
              ))}
            </select>
          </div>
        </div>
        <div className="tr">
          <span
            className={"livechip dh-status is-" + status.tone}
            role="status"
            data-lf-live-chip="true"
            data-lf-home-status={status.kind}
            data-lf-live-tone={status.tone}
          >
            <span className="d" aria-hidden="true" />
            {status.text}
          </span>
          <div className="langswitch" role="group" aria-label={tr("语言", "Language")} data-lf-locale-switch="true">
            <button type="button" className={locale === "en" ? "on" : ""} aria-pressed={locale === "en"} data-lf-locale="en" onClick={() => setLocale("en")}>
              EN
            </button>
            <button type="button" className={locale === "zh" ? "on" : ""} aria-pressed={locale === "zh"} data-lf-locale="zh" onClick={() => setLocale("zh")}>
              中文
            </button>
          </div>
        </div>
      </header>
      <div className="body dh-body" data-lf-body="true">
        <nav className="rail dh-rail" data-lf-rail="true" aria-label={tr("主导航", "Main navigation")}>
          <button
            type="button"
            className={"rnav" + (props.active === "home" ? " on" : "")}
            data-lf-rail-btn="home"
            aria-current={props.active === "home" ? "page" : undefined}
            title={tr("工作台", "Workbench")}
            aria-label={tr("工作台", "Workbench")}
            onClick={props.onHome}
          >
            <span className="rnav-ico">
              <IconWorkbench />
            </span>
            <span className="rnav-label">{tr("工作台", "Workbench")}</span>
          </button>
          <button
            type="button"
            className={"rnav" + (props.active === "settings" ? " on" : "")}
            data-lf-rail-btn="settings"
            aria-current={props.active === "settings" ? "page" : undefined}
            title={tr("设置", "Settings")}
            aria-label={tr("设置", "Settings")}
            onClick={props.onSettings}
          >
            <span className="rnav-ico">
              <IconSettings />
            </span>
            <span className="rnav-label">{tr("设置", "Settings")}</span>
          </button>
        </nav>
        {props.children}
      </div>
    </>
  );
}
