// Design D guard for the local page (operator decision D1/D-mockup, 2026-12-19): one ground
// `#fff`, ink `#121318` as the ONE functional accent, orange only for brand (`#e8590c`) and
// confirmation (`#c2410c` allow-once + pending badge), amber wait tint, neutral silver-glass
// stage, monochrome Dock, no blue functional accent, bundled Inter + Noto SC, and the literal
// mockup geometry. Reads the D stylesheet/component and measures contrast; the real-browser
// `gate:local` separately asserts the rendered boxes against the mockup DOM (≤1px) and palette.
import { describe, expect, it } from "vitest";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const dCss = readFileSync(path.join(here, "d.css"), "utf8");
const navCss = readFileSync(path.join(here, "dNavPages.css"), "utf8");
const component = readFileSync(path.join(here, "DWorkbench.tsx"), "utf8");
const desktopWorkbench = readFileSync(path.join(here, "DDesktopWorkbench.tsx"), "utf8");
const desktopOps = readFileSync(path.join(here, "DDesktopOps.tsx"), "utf8");
const desktopStage = readFileSync(path.join(here, "DDesktopStage.tsx"), "utf8");
const desktopShellCss = readFileSync(path.join(here, "dDesktopShell.css"), "utf8");
const desktopOpsCss = readFileSync(path.join(here, "dDesktopOps.css"), "utf8");
const desktopStageCss = readFileSync(path.join(here, "dDesktopStage.css"), "utf8");
const model = readFileSync(path.join(here, "dModel.ts"), "utf8");
const localApp = readFileSync(path.join(here, "LocalApp.tsx"), "utf8");
const copy = readFileSync(path.join(here, "localAiCopy.ts"), "utf8");

function rgb(hex: string): [number, number, number] {
  const value = hex.replace("#", "");
  return [0, 2, 4].map((at) => parseInt(value.slice(at, at + 2), 16)) as [number, number, number];
}
function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((channel) => {
    const c = channel / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(foreground: string, background: string): number {
  const a = luminance(foreground);
  const b = luminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}
function hsl(hex: string): { hue: number; chroma: number; saturation: number } {
  const [r, g, b] = rgb(hex).map((channel) => channel / 255) as [number, number, number];
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const chroma = max - min;
  let hue = 0;
  if (chroma > 0) {
    if (max === r) hue = ((g - b) / chroma) % 6;
    else if (max === g) hue = (b - r) / chroma + 2;
    else hue = (r - g) / chroma + 4;
    hue *= 60;
    if (hue < 0) hue += 360;
  }
  const lightness = (max + min) / 2;
  const saturation = chroma === 0 ? 0 : chroma / (1 - Math.abs(2 * lightness - 1));
  return { hue, chroma, saturation };
}

describe("Option D palette: ink functional + orange brand/confirmation only", () => {
  it("declares the D token block once in d.css and keeps ink as the functional accent", () => {
    expect(dCss).toMatch(/--ink:#121318/);
    expect(dCss).toMatch(/--blue:#121318/);
    expect(dCss).toMatch(/--amber:#a45f00/);
    expect(dCss).toMatch(/--green:#178a57/);
    expect(dCss).toMatch(/--amber-line:#f2d6a8/);
    expect(dCss).toMatch(/--green-soft:#ecf8f2/);
    // Confirm CTA and pending badge are the only #c2410c fills.
    const confirmLines = dCss.split("\n").filter((line) => line.includes("#c2410c"));
    expect(confirmLines.length).toBeGreaterThan(0);
    for (const line of confirmLines) {
      expect(/\.mini\.dark|\.livechip\.warn \.d|\.dicon \.num|\.pchip\.warn i/.test(line), `confirm orange outside CTA/badge: ${line.slice(0, 120)}`).toBe(true);
    }
    // Brand arc orange is the bundled mark asset; the only other #e8590c uses are the paused dot
    // and the warn chip dot (confirmation/wait state), never a functional control.
    const brandOrangeLines = dCss.split("\n").filter((line) => line.includes("#e8590c"));
    for (const line of brandOrangeLines) {
      expect(/\.livechip\.warn \.d|\.live-dot\.paused i/.test(line), `brand orange outside brand/warn state: ${line.slice(0, 120)}`).toBe(true);
    }
  });

  it("holds WCAG AA (≥4.5:1) on the D text pairs the workbench draws", () => {
    const pairs: [string, string, string][] = [
      ["ink on white", "#121318", "#ffffff"],
      ["ink2 on white", "#343742", "#ffffff"],
      ["white on allow-once CTA", "#ffffff", "#c2410c"],
      ["wait amber on wait bg", "#6e4500", "#fff6e6"],
      ["amber title on approve card", "#4a3412", "#fffdf8"],
      ["ink step detail on white", "#2a2e39", "#ffffff"],
      ["done title on white", "#4a4e5a", "#ffffff"],
      ["white on dark button", "#ffffff", "#121318"],
      ["done check ink on white", "#0e7a49", "#ffffff"],
      ["terminal fg on terminal bg", "#b9c2d6", "#0e1117"],
      ["terminal prompt on terminal bg", "#78e0a6", "#0e1117"],
      ["approval strip on amber", "#6e4500", "#fff6e6"]
    ];
    for (const [label, foreground, background] of pairs) {
      expect(contrast(foreground, background), `${label}: ${foreground} on ${background}`).toBeGreaterThanOrEqual(4.5);
    }
    expect(contrast("#ffffff", "#c2410c")).toBeCloseTo(5.18, 1);
  });

  it("has no blue/purple functional hue; orange stays warm and semantic green is labelled", () => {
    const hexes = dCss.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [];
    for (const raw of hexes) {
      const value = raw.toLowerCase();
      if (value.length === 4 || value.length !== 7) continue;
      const { hue, chroma } = hsl(value);
      if (chroma <= 0.2) continue; // neutral grey / silver glass / terminal ink text
      const warm = hue <= 60; // red / orange / amber / yellow
      const green = hue >= 100 && hue <= 170; // semantic ok / prompt / traffic light green
      expect(warm || green, `${value} has hue ${hue.toFixed(0)}° (blue/purple/cyan is forbidden under D)`).toBe(true);
    }
    // The legacy `--blue` name is kept only as an alias of ink; no blue value survives.
    expect(dCss).toMatch(/--blue:#121318/);
  });

  it("bundles Inter + Noto SC as local woff2 faces so the page needs no host font", () => {
    for (const family of ["Inter", "Noto SC"]) {
      const faces = [...dCss.matchAll(new RegExp(`@font-face\\{font-family:'${family}';src:url\\('\\./fonts/[^']+'\\)`, "g"))];
      expect(faces.length, `${family} faces`).toBeGreaterThanOrEqual(3);
    }
    for (const weight of ["inter-400", "inter-500", "inter-600", "inter-700", "sc-400", "sc-500", "sc-700"]) {
      expect(existsSync(path.join(here, "fonts", `${weight}.woff2`)), `fonts/${weight}.woff2`).toBe(true);
    }
    // Font faces are inlined into the single built HTML (vite config raises the inline limit).
    const vite = readFileSync(path.join(here, "..", "..", "vite.config.ts"), "utf8");
    expect(vite).toMatch(/assetsInlineLimit:\s*10\s*\*\s*1024\s*\*\s*1024/);
  });

  it("keeps the D chrome and the real desktop geometry: 52 topbar / 68 labelled rail / 320 ops / default windows / monochrome Dock", () => {
    expect(dCss).toMatch(/\.app \.topbar\{\s*height:52px; flex:0 0 52px;/);
    expect(navCss).toMatch(/\.app \.body\{grid-template-columns:68px 320px 1fr\}/);
    expect(navCss).toMatch(/\.app \.body\.page-mode\{[\s\S]*?grid-template-columns:68px minmax\(0,1fr\)/);
    expect(navCss).toMatch(/\.app \.rail\{width:68px;/);
    expect(navCss).toContain(".app button.rnav{");
    expect(navCss).toMatch(/\.rnav-label\{[^}]*font-size:9\.5px/);
    expect(dCss).toMatch(/\.app \.browser-win\{left:28px; top:24px; width:744px; height:566px/);
    expect(dCss).toMatch(/\.app \.terminal-win\{left:auto; right:28px; top:70px; width:368px; height:336px/);
    // The old draggable window manager is gone; 2.2.14 is a view-only frame with neutral controls.
    expect(dCss).toMatch(/\.app \.winbar\{cursor:grab; user-select:none; touch-action:none/);
    expect(dCss).toMatch(/\.app \.wbtn\{appearance:none/);
    expect(dCss).toMatch(/\.app \.win\.is-maxed\{[^}]*transform:none !important/);
    expect(dCss).toMatch(/\.app \.win-resize\{position:absolute; z-index:20; background:transparent; touch-action:none\}/);
    expect(dCss).toMatch(/\.app \.win-resize-se\{right:0; bottom:0; width:14px; height:14px; cursor:nwse-resize\}/);
    expect(dCss).toMatch(/\.app \.win\.is-resizing\{transition:none; user-select:none\}/);
    expect(desktopStage).toContain("data-lf-window-close");
    expect(desktopStage).toContain("data-lf-window-min");
    expect(desktopStage).toContain("data-lf-window-max");
    expect(desktopStage).toContain("data-lf-main-window");
    expect(desktopStage).toContain("data-lf-window-title");
    expect(desktopStage).not.toContain("data-lf-win-drag");
    expect(desktopStage).not.toContain("data-lf-win-resize");
    expect(dCss).toMatch(/\.app \.dock\{[^}]*left:50%; bottom:16px/);
    expect(dCss).toMatch(/\.app \.dicon\.browser\{background:linear-gradient\(160deg,#4a4d55,#121318\)\}/);
    // Stage is neutral silver glass (no blue/purple gradient).
    expect(dCss).toMatch(/\.app \.stage\{[^}]*radial-gradient\(820px 460px at 14% 8%, #ffffff/);
    expect(dCss).toMatch(/\.app \.stage\{[^}]*linear-gradient\(150deg,#edeff2 0%,#e2e5ea 42%,#eef0f3 76%,#fafbfc 100%\)/);
    expect(dCss).toMatch(/\.app \.cmd\{[^}]*background:#141821/);
    expect(dCss).toMatch(/\.app \.cmd\{flex-wrap:wrap; row-gap:2px\}/);
    expect(dCss).toMatch(/\.app \.cmd span\{margin-left:0; flex-basis:100%; white-space:nowrap\}/);
  });

  it("gives the AI-ops steps their own scroll so a long task cannot squash the chips or clip the newest calls", () => {
    expect(dCss).toMatch(/\.app \.ops > \*\{flex-shrink:0\}/);
    expect(dCss).toMatch(/\.app \.ops > \.steps\{flex:1 1 auto; min-height:160px; overflow-y:auto; overflow-x:hidden; overscroll-behavior:contain/);
    expect(dCss).toMatch(/\.app \.chips\{flex-wrap:wrap; overflow:visible; row-gap:6px/);
    expect(dCss).toMatch(/\.app \.ops \.steps\{flex:none; min-height:0; overflow:visible\}/);
    // The 2.2.14 sidebar owns its body scroll; calls keep plan order (or newest-first without a
    // plan) and the digest/footers stay fixed. The old top-follow scroll logic was removed with
    // the old AI-ops body.
    expect(desktopOps).toContain("data-lf-ops-body");
    expect(desktopOps).toContain("data-lf-recent-call");
    expect(desktopOpsCss).toMatch(/\.dx-ops-body\s*\{[^}]*overflow-y:\s*auto/);
    expect(desktopOps).not.toContain("onFollowScroll");
  });

  it("keeps long task titles, terminal captions and shrunken stages from clipping or overlapping", () => {
    // Long task titles truncate inside the crumb instead of pushing the topbar past the viewport.
    expect(dCss).toMatch(/\.app \.crumb\{[^}]*min-width:0; max-width:100%; overflow:hidden\}/);
    expect(dCss).toMatch(/\.app \.crumb-machine\{[^}]*flex:0 0 auto; max-width:180px; min-width:0; overflow:hidden\}/);
    expect(dCss).toMatch(/\.app \.crumb-machine-text\{[^}]*text-overflow:ellipsis; white-space:nowrap\}/);
    expect(dCss).toMatch(/\.app button\.crumb-task\{[^}]*min-width:0; flex:0 1 auto; overflow:hidden; text-overflow:ellipsis/);
    // The observation caption owns its own strip; the text below it starts after the caption.
    expect(dCss).toMatch(/\.app \.terminal-win \.obs-caption ~ \.term-body\{padding-top:28px\}/);
    // Narrow stack: the stage may shrink to the remaining height instead of overflowing the app.
    expect(dCss).toMatch(/\.app \.stagewrap\{grid-column:2; grid-row:2; padding:0 8px 8px; min-height:0\}/);
    expect(dCss).toMatch(/\.app \.stage\{min-height:0\}/);
    // View-only stage: windows stay inside the stage surface via layout/CSS; no drag/clamp refs.
    expect(desktopStage).toContain("dx-stage-surface");
    expect(desktopStage).not.toContain("dClampBox");
    expect(desktopStage).not.toContain("keepInStage");
    // The task menu anchors to the wrapped topbar and fits the phone width instead of hanging
    // off the right edge; unbroken task-title tokens wrap inside the ops subtitle.
    expect(dCss).toMatch(/\.app \.topbar\{[^}]*position:relative; z-index:20/);
    expect(dCss).toMatch(/\.app \.topbar\.menu-open\{z-index:260\}/);
    expect(dCss).toMatch(/\.d-pop\.task-menu\{position:absolute; left:208px; top:calc\(100% \+ 6px\)/);
    expect(dCss).toMatch(/\.d-pop\.right\{position:absolute; right:12px; top:calc\(100% \+ 6px\)\}/);
    expect(dCss).toMatch(/\.app \.d-pop\.task-menu\{left:12px; right:12px; width:auto; max-width:none\}/);
    // The four rail destinations are the only navigation entries; the old sparkle/gear/mission/more
    // controls and their page-like overlays are gone.
    expect(component).toContain("data-lf-rail-btn={key}");
    for (const removed of ['data-lf-rail-btn="ai"', 'data-lf-rail-btn="settings"', 'data-lf-rail-btn="mission"', 'data-lf-rail-btn="more"', 'data-lf-more-menu']) {
      expect(component, `removed rail control ${removed}`).not.toContain(removed);
    }
    expect(component).toContain("pageContent");
    expect(navCss).toMatch(/\.d-page-main\{/);
    expect(dCss).toMatch(/\.app \.ops-sub\{[^}]*overflow-wrap:anywhere\}/);
    expect(dCss).toMatch(/\.app \.hist-row > span:first-child\{min-width:0; overflow-wrap:anywhere\}/);
    expect(dCss).toMatch(/\.app \.ops-notice\{[^}]*overflow-wrap:anywhere\}/);
    expect(component).toContain('className={"topbar" + (taskMenuOpen || accountOpen ? " menu-open" : "")}');
    // 2.2.14: the desktop AI workbench is a read-only ops + stage composition; the old collapsible
    // AI-ops strip is gone (inline pages keep their own shell).
    expect(desktopWorkbench).toContain("DDesktopOps");
    expect(desktopWorkbench).toContain("DDesktopStage");
    expect(desktopWorkbench).toContain('data-lf-desktop="true"');
    expect(desktopShellCss).toMatch(/\.app \.body\.dx-body\s*\{[^}]*grid-template-columns:\s*68px 320px minmax\(0,\s*1fr\)/);
  });

  it("ships the D workbench, not the retired P1 sidebar/stage or ai.css", () => {
    for (const retired of ["AiOpsSidebar", "ActionCard", "ApprovalCard", "WindowStage", "MissionControl", "aiIcons", "ai.css"]) {
      expect(localApp).not.toContain(retired);
      expect(component).not.toContain(retired);
      expect(existsSync(path.join(here, `${retired}.tsx`)), `${retired} removed`).toBe(false);
      expect(existsSync(path.join(here, `${retired}.css`)), `${retired}.css removed`).toBe(false);
    }
    expect(localApp).toContain('import "./d.css"');
    expect(component).toContain("data-lf-rail");
    expect(component).toContain("data-lf-live-chip");
    expect(component).not.toContain("data-lf-approval");
    expect(component).not.toContain("data-lf-pause");
    // 2.2.14 read-only workbench: A/B/C live strip, film, task Dock, 窗口总览 and honest states.
    expect(desktopStage).toContain("data-lf-live-strip");
    expect(desktopStage).toContain("data-lf-overview");
    expect(desktopStage).toContain("data-lf-run-tail");
    expect(desktopStage).toContain("data-lf-film-item");
    expect(desktopStage).toContain("data-lf-dock");
    expect(desktopStage).toContain("data-lf-failure");
    expect(desktopStage).toContain("data-lf-disconnect");
    expect(desktopStage).toContain("data-lf-idle");
    expect(desktopOps).toContain("data-lf-ops");
    // No operator-control hooks, handlers or verbs in the new workbench: the AI is automatic and
    // the operator observes/switches view only. Backend routes stay in LocalApp for rollback.
    const newUi = `${desktopWorkbench}\n${desktopOps}\n${desktopStage}`;
    for (const forbidden of [
      "data-lf-pause",
      "data-lf-approval",
      "data-lf-approval-allow",
      "data-lf-approval-deny",
      "data-lf-takeover",
      "data-lf-handback",
      "data-lf-end-task",
      "data-lf-cancel-call",
      "pendingApprovals",
      "onDecide",
      "onTogglePause",
      "onTakeover",
      "onHandback",
      "onOpenEnd",
      "onCancelCall",
      "暂停",
      "审批",
      "允许",
      "拒绝",
      "交还",
      "重试"
    ]) {
      expect(newUi, `operator control ${forbidden} must not be rendered by the 2.2.14 workbench`).not.toContain(forbidden);
    }
    expect(copy).toContain("窗口总览");
    expect(component).toContain("useAiCopy");
    expect(model).toContain("AI 正在操作");
    expect(model).toContain("任务已完成");
    // No visible ellipsis hack on the machine crumb; the select is an invisible overlay so the
    // crumb renders the plain `本机 / <MACHINE>` text with the `·` separator.
    expect(component).toContain("crumb-machine-text");
    expect(component).not.toContain("⌄");
    // The Option D sheets for the new workbench keep the 11px floor and reduced-motion safety.
    for (const sheet of [desktopShellCss, desktopOpsCss, desktopStageCss]) {
      expect(sheet).not.toMatch(/font-size:\s*(?:[0-9]|10)(?:\.\d+)?px/);
    }
    expect(`${desktopOpsCss}\n${desktopStageCss}`).toMatch(/@media \(prefers-reduced-motion: reduce\)/);
  });

  it("keeps D responsive breakpoints and reduced-motion safety", () => {
    for (const width of ["1360px", "1100px", "860px", "560px"]) {
      expect(dCss, `breakpoint ${width}`).toContain(`@media (max-width: ${width})`);
    }
    expect(dCss).toMatch(/@media \(prefers-reduced-motion: reduce\)/);
    expect(dCss).toContain(":focus-visible");
    // The app is full-bleed at 100vw/100dvh and stacks/hides nothing critical in a way that would
    // require horizontal scrolling; the gate measures scrollWidth at 1200 and 760.
    expect(dCss).toMatch(/\.app\.d-app\{[\s\S]*?width:\s*100vw; height:\s*100vh; height:\s*100dvh/);
  });
});
