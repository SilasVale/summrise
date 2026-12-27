/**
 * First-run onboarding: one white card on the D ground with the three choices — use this machine
 * only / create a group / join a group. English is the default; Chinese comes from the locale
 * store. No sign-in, no operator token, no console URL. Kept as its own component so
 * `LocalOnboarding` (legacy retained) keeps its own tests.
 */
import logoUrl from "../logo.svg";
import { useTr } from "./locale";

export type DOnboardingProps = {
  onUseAlone: () => void;
  onCreate: () => void;
  onJoin: () => void;
};

export function DOnboarding({ onUseAlone, onCreate, onJoin }: DOnboardingProps) {
  const tr = useTr();
  return (
    <div className="lf-onboarding d-onboarding" data-lf-onboarding="true">
      <section className="d-onboard-card" aria-labelledby="d-onboarding-title">
        <div className="d-onboard-brand">
          <img src={logoUrl} alt="" width={38} height={38} />
          <span>Summrise</span>
        </div>
        <p className="d-onboard-eyebrow">{tr("首次使用", "Getting started")}</p>
        <h1 id="d-onboarding-title" className="d-onboard-title">
          {tr("这台机器已就绪", "This machine is ready")}
        </h1>
        <p className="d-onboard-sub">
          {tr(
            "可以只在本机使用，不加入群组、不登录、不需要控制台地址；也可以把它接入一组自己的私有机器，管理员共同确认变更。无论选哪一种，本机的 Terminal、Files、Runs 与 AI 客户端接入都照常可用。",
            "Use it on this machine only — no group, no sign-in, no console address — or connect it to your own private machines, where admins confirm changes together. Either way, this machine's Terminal, Files, Runs and AI client access keep working as usual."
          )}
        </p>
        <div className="d-onboard-choices">
          <button type="button" className="d-onboard-choice d-onboard-main" data-lf-onboard-use-alone="true" onClick={onUseAlone}>
            <span className="d-onboard-choice-title">{tr("仅使用本机", "Use this machine only")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "不加入群组，只在这台机器上使用 Local；之后可随时创建或加入群组。",
                "Don't join a group; just use Local on this machine. You can create or join a group later at any time."
              )}
            </span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-create="true" onClick={onCreate}>
            <span className="d-onboard-choice-title">{tr("创建群组", "Create a group")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "这台机器成为第一位管理员，并填入离线保存的恢复锚点公钥。",
                "This machine becomes the first admin, and you enter the offline recovery anchor's public key."
              )}
            </span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-join="true" onClick={onJoin}>
            <span className="d-onboard-choice-title">{tr("加入群组", "Join a group")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "粘贴管理员发来的邀请链接或一次性邀请码。",
                "Paste the invite link or one-time invite code an admin sent you."
              )}
            </span>
          </button>
        </div>
        <p className="d-onboard-foot">
          {tr(
            "加入群组需要管理员给出的邀请链接或邀请码；群组里的 AI 任务只读观察。要停止或恢复 AI，请用任务所在机器的桌面托盘 Stop/Resume AI Work 或 scripts/operator-stop；页面没有暂停、审批或接管入口。",
            "Joining a group needs an invite link or code from an admin; AI tasks in the group are observed read-only. To stop or resume AI use the desktop tray Stop/Resume AI Work or scripts/operator-stop on the task machine; this page has no pause, approval or takeover control."
          )}
        </p>
      </section>
    </div>
  );
}

export default DOnboarding;
