/**
 * First-run onboarding in the Option D Chinese voice: one white card on the D ground with the
 * three choices — 仅使用本机 / 创建群组 / 加入群组. No sign-in, no operator token, no console URL.
 * Kept as its own component so `LocalOnboarding` (legacy retained) keeps its own tests.
 */
import logoUrl from "../logo.svg";

export type DOnboardingProps = {
  onUseAlone: () => void;
  onCreate: () => void;
  onJoin: () => void;
};

export function DOnboarding({ onUseAlone, onCreate, onJoin }: DOnboardingProps) {
  return (
    <div className="lf-onboarding d-onboarding" data-lf-onboarding="true">
      <section className="d-onboard-card" aria-labelledby="d-onboarding-title">
        <div className="d-onboard-brand">
          <img src={logoUrl} alt="" width={38} height={38} />
          <span>Summrise</span>
        </div>
        <p className="d-onboard-eyebrow">首次使用</p>
        <h1 id="d-onboarding-title" className="d-onboard-title">
          这台机器已就绪
        </h1>
        <p className="d-onboard-sub">
          可以只在本机使用，不加入群组、不登录、不需要控制台地址；也可以把它接入一组自己的私有机器，管理员共同确认变更。无论选哪一种，本机的
          Terminal、Files、Runs 与 AI 客户端接入都照常可用。
        </p>
        <div className="d-onboard-choices">
          <button type="button" className="d-onboard-choice d-onboard-main" data-lf-onboard-use-alone="true" onClick={onUseAlone}>
            <span className="d-onboard-choice-title">仅使用本机</span>
            <span className="d-onboard-choice-note">不加入群组，只在这台机器上使用 Local；之后可随时创建或加入群组。</span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-create="true" onClick={onCreate}>
            <span className="d-onboard-choice-title">创建群组</span>
            <span className="d-onboard-choice-note">这台机器成为第一位管理员，并填入离线保存的恢复锚点公钥。</span>
          </button>
          <button type="button" className="d-onboard-choice" data-lf-onboard-join="true" onClick={onJoin}>
            <span className="d-onboard-choice-title">加入群组</span>
            <span className="d-onboard-choice-note">粘贴管理员发来的邀请链接或一次性邀请码。</span>
          </button>
        </div>
        <p className="d-onboard-foot">
          加入群组需要管理员给出的邀请链接或邀请码；群组里的 AI 任务只读观察，暂停、接管与确认只在任务所在机器的本机页面操作。
        </p>
      </section>
    </div>
  );
}

export default DOnboarding;
