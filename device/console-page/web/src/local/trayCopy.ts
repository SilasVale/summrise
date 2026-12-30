/**
 * The break-glass control lives in the desktop tray, outside the page. Name both its location
 * and its menu labels wherever the page tells a beginner how to stop or resume the AI.
 */
type Tr = (zh: string, en: string) => string;

const STOP_ZH = "右键点击屏幕右下角任务栏的 Summrise 图标，选择 Stop AI Work";
const STOP_EN =
  "right-click the Summrise icon in the taskbar at the lower right of the screen and choose Stop AI Work";
const RESUME_ZH = "右键点击屏幕右下角任务栏的 Summrise 图标，选择 Resume AI Work";
const RESUME_EN =
  "right-click the Summrise icon in the taskbar at the lower right of the screen and choose Resume AI Work";

export function trayStop(tr: Tr): string {
  return tr(STOP_ZH, STOP_EN);
}

export function trayResume(tr: Tr): string {
  return tr(RESUME_ZH, RESUME_EN);
}

export function trayStopOrResume(tr: Tr): string {
  return tr(
    "右键点击屏幕右下角任务栏的 Summrise 图标，选择 Stop AI Work 或 Resume AI Work",
    "right-click the Summrise icon in the taskbar at the lower right of the screen and choose Stop AI Work or Resume AI Work"
  );
}
