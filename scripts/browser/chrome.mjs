// Chrome discovery, profile placement and the missing-browser error.
// Split from scripts/device-ui-browser.mjs (architecture refactor R5); the entry
// module re-exports these names so existing import paths are unchanged.
import { spawnSync } from 'node:child_process';
import { accessSync, constants, existsSync, readdirSync, realpathSync, statfsSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';

export class MissingBrowser extends Error {}

// THE BROWSER THAT RUNS THE GATE IS NOT ALWAYS THE ONE ON PATH. A developer box can have a
// Chromium from Playwright's cache while the PATH `google-chrome` is broken, and the gate used
// to run the broken one. An explicit override stays authoritative - even a wrong one, so a
// typo is reported instead of silently replaced - and otherwise the newest cached Playwright
// Chromium is tried before the PATH names. CI pins CHROME for its browser gates, so its
// resolution is unchanged; a CI job without a Playwright cache keeps the same PATH order.
export function browserCandidates(env = process.env, {
  cacheRoot = join(homedir(), '.cache', 'ms-playwright'), readdir = readdirSync, exists = existsSync,
} = {}) {
  if (env.CHROME) return [env.CHROME];
  if (env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return [env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH];
  const candidates = [];
  let entries = [];
  try { entries = readdir(cacheRoot); } catch { /* no Playwright cache: the PATH decides */ }
  // Every installed revision stays side by side; the newest one is the best intact candidate.
  const revisions = entries.filter(name => /^chromium-\d+$/.test(name))
    .sort((a, b) => Number(b.slice('chromium-'.length)) - Number(a.slice('chromium-'.length)));
  for (const revision of revisions) {
    for (const layout of ['chrome-linux64/chrome', 'chrome-linux/chrome', 'chrome-mac/Chromium.app/Contents/MacOS/Chromium', 'chrome-win/chrome.exe']) {
      const candidate = join(cacheRoot, revision, layout);
      if (exists(candidate)) candidates.push(candidate);
    }
  }
  return [...candidates, 'google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'];
}

export function findChrome() {
  const chrome = browserCandidates().find(name => spawnSync(name, ['--version'], { stdio: 'ignore', timeout: 5000 }).status === 0);
  if (!chrome) throw new MissingBrowser('no Chromium found (set CHROME to an installed browser)');
  if (typeof WebSocket !== 'function' || typeof fetch !== 'function') throw new MissingBrowser('Node with built-in WebSocket and fetch is required');
  return chrome;
}

// THE PROFILE AND CHROME'S SHARED MEMORY BELONG ON tmpfs WHEN THERE IS ONE. The host's disk is
// the bottleneck for a browser launch (a fresh profile is thousands of small writes), and a
// tmpfs profile plus tmpfs shared memory is what makes the difference between a launch that
// publishes its port in seconds and one that crawls for minutes. A container with a tiny
// /dev/shm (64 MB on GitHub Actions) keeps the temporary directory and --disable-dev-shm-usage,
// so the CI environment is unchanged.
export const BROWSER_PROFILE_MIN_FREE_BYTES = 512 * 1024 * 1024;

export function browserProfileRoot({ shm = '/dev/shm', statfs = statfsSync, access = accessSync } = {}) {
  try {
    const stats = statfs(shm);
    if (stats.bavail * stats.bsize >= BROWSER_PROFILE_MIN_FREE_BYTES) {
      access(shm, constants.W_OK);
      return shm;
    }
  } catch { /* no usable tmpfs: the temporary directory is the portable answer */ }
  return realpathSync(tmpdir());
}

// `--disable-dev-shm-usage` exists for containers whose /dev/shm is too small: Chrome then puts
// shared memory on the same disk as the profile. With the profile already on a roomy tmpfs the
// flag only moves shared memory back to the slow disk.
export function browserSharedMemoryArgs(profileRoot) {
  return profileRoot === '/dev/shm' ? [] : ['--disable-dev-shm-usage'];
}
