/**
 * First-run onboarding: one white card on the D ground with the three choices — use this machine
 * only / create a group / join a group. English is the default; Chinese comes from the locale
 * store. No sign-in, no operator token, no console URL. Kept as its own component so
 * `LocalOnboarding` (legacy retained) keeps its own tests.
 */
import logoUrl from "../logo.svg";
import { useTr } from "./locale";
import { trayStop } from "./trayCopy";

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
            "先选一种用法。之后可以在「设置 → 设备与群组」里创建或加入群组。",
            "Pick one way to start. You can create or join a group later in Settings → Devices & groups."
          )}
        </p>
        <div className="d-onboard-choices">
          <button type="button" className="d-onboard-choice d-onboard-main" data-lf-onboard-use-alone="true" onClick={onUseAlone}>
            <span className="d-onboard-choice-title">{tr("仅使用本机（推荐）", "Use this machine only (recommended)")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "先用 AI 操作这台电脑。不需要群组或登录。",
                "Start with AI on this computer. No group or sign-in needed."
              )}
            </span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-create="true" onClick={onCreate}>
            <span className="d-onboard-choice-title">{tr("创建群组", "Create a group")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "把几台自己的电脑连在一起。需要先准备离线恢复密钥，下一步会说明。",
                "Connect a few of your own computers. You need an offline recovery key first; the next step explains it."
              )}
            </span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-join="true" onClick={onJoin}>
            <span className="d-onboard-choice-title">{tr("加入群组", "Join a group")}</span>
            <span className="d-onboard-choice-note">
              {tr(
                "用管理员发来的邀请链接或邀请码加入群组。",
                "Join with an invite link or code from an admin."
              )}
            </span>
          </button>
        </div>
        <p className="d-onboard-foot">
          {tr(
            `只是让 AI 操作这台电脑，选「仅使用本机」就可以。随时可以停止 AI：${trayStop(tr)}。`,
            `If you only want AI to work on this computer, choose Use this machine only. You can stop the AI at any time: ${trayStop(tr)}.`
          )}
        </p>
      </section>
    </div>
  );
}

export default DOnboarding;
