#!/usr/bin/env node
// The journey simulation: seven operator tasks, walked in a real Chromium, with the human steps
// counted by the page itself rather than by the script that drove it.
//
//   node scripts/journey-sim.mjs
//
// It is the empirical half of /mnt/build/page-redesign/flow-audit.md: the audit strung the source
// paths together and inferred the step counts; this script performs the shortest path it can find
// in the built page and measures how many human actions that took. A step is a click, a tab
// switch, a select change, or an Enter that submits; typing is free, and opening a sheet is the
// click that opened it. The counter is injected with addInitScript and records its own
// descriptors, so the step list is the page's evidence, not the driver's claim.
//
// Outputs: the results JSON (JOURNEY_RESULTS), screenshots of failures (JOURNEY_SHOTS), and the
// console log this process prints.

import { existsSync, readdirSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';

import {
  DEVICE, NOW, TOKENS, createFixture, findChromium, installRoutes, launch, readIndex,
  signIn, startServer
} from './journey-harness.mjs';

const HERE = path.dirname(new URL(import.meta.url).pathname);
const RESULTS = process.env.JOURNEY_RESULTS
  ?? '/mnt/build/page-redesign/journey-results.json';
const SHOTS = process.env.JOURNEY_SHOTS
  ?? '/mnt/build/page-redesign/journey-shots';
const ROOT = process.env.JOURNEY_ROOT ?? path.join('/dev/shm', `journey-sim-${process.pid}-${Date.now()}`);
const ATTEMPTS = Number(process.env.JOURNEY_ATTEMPTS ?? 2);
const ONLY = process.env.JOURNEY_ONLY ? new Set(process.env.JOURNEY_ONLY.split(',')) : null;

const BUDGET = 3; // DESIGN-CONSTITUTION C2: a high-frequency task is at most three steps.

// ---------------------------------------------------------------------------------------------
// The counter. It is installed before every document and records what a person did, with the
// control's own words: a click on an interactive control, a select change, or Enter in a field.
// A click that focuses a text field is not a step, and neither is typing.
const COUNTER = () => {
  const steps = [];
  const describe = (el) => {
    const text = (
      el.getAttribute('aria-label') ||
      el.getAttribute('title') ||
      el.innerText ||
      el.value ||
      el.tagName
    ).trim().replace(/\s+/g, ' ').slice(0, 90);
    const role = el.getAttribute('role');
    const tag = el.tagName.toLowerCase();
    return `${role ? `${tag}[role=${role}]` : tag}: ${text}`;
  };
  const interactive = (el) =>
    el.closest(
      'button, a[href], summary, [role="tab"], [role="button"], [role="menuitem"], [role="option"], ' +
        'select, input[type="checkbox"], input[type="radio"], label.check'
    );
  let lastSubmitClick = false;
  window.__journey = {
    steps,
    reset() {
      steps.length = 0;
    },
    record(kind, label) {
      steps.push({ kind, label });
    }
  };
  document.addEventListener(
    'click',
    (event) => {
      const el = interactive(event.target);
      if (!el) return;
      lastSubmitClick = el.tagName === 'BUTTON' && el.closest('form') !== null;
      steps.push({ kind: 'click', label: describe(el) });
      setTimeout(() => {
        lastSubmitClick = false;
      }, 0);
    },
    true
  );
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key !== 'Enter' || event.isComposing) return;
      const el = event.target;
      if (!(el.closest('input, select, textarea') || el.closest('form'))) return;
      if (lastSubmitClick) return;
      steps.push({ kind: 'submit', label: describe(el) });
    },
    true
  );
  document.addEventListener(
    'change',
    (event) => {
      if (event.target.matches('select')) {
        steps.push({ kind: 'select', label: `${describe(event.target)}=${event.target.value}` });
      }
    },
    true
  );
};

// ---------------------------------------------------------------------------------------------
// Readiness: each destination is ready when its own content is drawn, not when the navigation
// ended. These are the page's own landmarks.
async function waitForDestination(page, start) {
  if (start === 'home') {
    await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: 20_000 });
    await page.locator('.machine-summary').waitFor({ state: 'visible', timeout: 20_000 });
  } else if (start === 'activity') {
    await page.locator('.timeline-row').first().waitFor({ state: 'visible', timeout: 20_000 });
  } else if (start === 'access') {
    await page.getByRole('heading', { name: 'Access', exact: true, level: 1 }).waitFor({ timeout: 20_000 });
    await page.getByRole('tab', { name: 'Clients and tokens' }).waitFor({ state: 'visible', timeout: 20_000 });
  } else {
    throw new Error(`unknown start destination ${start}`);
  }
}

const stepText = (steps) => steps.map((entry, index) => `${index + 1}. [${entry.kind}] ${entry.label}`);

// ---------------------------------------------------------------------------------------------
// The seven tasks. `run` is the shortest path the script could find; `success` asserts the task's
// own outcome; `extra` is filled in by the report from the measured list.
const TASKS = [
  {
    id: 'connect-first',
    name: 'First connect to a machine (get a usable client configuration)',
    start: 'home',
    extra: 'step 2 (Clients and tokens): the sheet opens on Endpoint although the task is the credential; steps 4+5 are two copies for one artifact (the token, then a config that still says <token>)',
    fix: 'Open Connect on the credential half; after Create, show one config with the real token and one Copy (the audit\'s C7-1 merge) -> 3 steps.',
    setup: (fixture) => {
      fixture.state.tokens = [];
    },
    async run(page) {
      await page.getByRole('button', { name: 'Connect a client' }).click();
      await page.getByRole('tab', { name: 'Clients and tokens' }).click();
      await page.getByLabel('Name', { exact: true }).fill('laptop-dsh');
      await page.getByRole('button', { name: 'Create token' }).click();
      await page.getByRole('button', { name: 'Copy token' }).click();
      await page.getByRole('button', { name: 'Copy configuration' }).click();
    },
    async success(page) {
      const clipboard = await page.evaluate(() => navigator.clipboard.readText());
      const tokenShown = await page.locator('.created-token .endpoint').textContent();
      return {
        ok: typeof tokenShown === 'string' && tokenShown.startsWith('srm_') && clipboard.includes('mcp-summrise'),
        detail: {
          tokenShown: tokenShown?.slice(0, 24),
          clipboardHasPlaceholder: clipboard.includes('<token>'),
          clipboard
        }
      };
    }
  },
  {
    id: 'home-terminal-command',
    name: 'Home -> open a machine terminal -> run one command',
    start: 'home',
    extra: 'step 4 (Open): the dialog confirms its own default pty and nothing else; step 1 also lands on Overview rather than Terminal',
    fix: 'New session opens the default pty directly, and Home\'s machine row gets a Terminal door (the audit\'s C7-2 merge) -> 3 steps.',
    async run(page) {
      await page.getByRole('button', { name: `Open ${DEVICE.name}` }).first().click();
      await page.getByRole('button', { name: 'Terminal', exact: true }).click();
      await page.getByRole('button', { name: 'New session' }).click();
      const dialog = page.getByRole('dialog', { name: 'New terminal session' });
      await dialog.getByRole('button', { name: 'Open' }).click();
      await page.locator('.term-host .xterm').waitFor({ state: 'visible', timeout: 20_000 });
      await page.locator('.term-host .xterm').click();
      await page.keyboard.type('echo hello');
      await page.keyboard.press('Enter');
    },
    async success(page, fixture) {
      await page.waitForFunction(
        () => document.querySelector('.term-host .xterm-rows')?.textContent?.includes('hello from the simulated shell') ?? false,
        undefined,
        { timeout: 15_000 }
      );
      return {
        ok: true,
        detail: {
          rows: await page.locator('.term-host .xterm-rows').textContent(),
          writes: fixture.state.echoWrites
        }
      };
    }
  },
  {
    id: 'call-detail',
    name: 'Look at one call in detail (evidence, request/response)',
    start: 'activity',
    async run(page) {
      await page.locator('.timeline-row button.timeline-line').first().click();
    },
    async success(page) {
      const region = page.getByRole('region', { name: 'Selected evidence details' });
      await region.waitFor({ state: 'visible', timeout: 10_000 });
      const text = await region.textContent();
      return { ok: text.length > 20, detail: { evidenceText: text.slice(0, 200) } };
    }
  },
  {
    id: 'enroll-machine',
    name: 'Add a machine (enroll)',
    start: 'home',
    async run(page) {
      await page.getByRole('button', { name: 'Add a machine' }).first().click();
      await page.getByRole('button', { name: 'Copy command' }).click();
    },
    async success(page) {
      const command = await page.locator('.enroll pre.code').textContent();
      const clipboard = await page.evaluate(() => navigator.clipboard.readText());
      return {
        ok: Boolean(command) && clipboard.trim() === command.trim(),
        detail: { command, clipboard }
      };
    }
  },
  {
    id: 'today-failures',
    name: "See all of today's failed calls",
    start: 'home',
    async run(page) {
      await page.getByRole('button', { name: /Today \d+ of \d+ calls failed/ }).click();
    },
    async success(page) {
      const chip = page.getByRole('button', { name: 'Failures only' });
      await chip.waitFor({ state: 'visible', timeout: 10_000 });
      const pressed = await chip.getAttribute('aria-pressed');
      const rows = await page.locator('.timeline-row').count();
      return { ok: pressed === 'true', detail: { failuresOnlyPressed: pressed, rows } };
    }
  },
  {
    id: 'revoke-access',
    name: 'Revoke one client access',
    start: 'access',
    setup: (fixture) => {
      fixture.state.tokens = TOKENS.map((entry) => ({ ...entry }));
    },
    async run(page) {
      await page.getByRole('tab', { name: 'Clients and tokens' }).click();
      await page.getByRole('button', { name: 'Revoke' }).first().click();
      await page.getByRole('button', { name: 'Revoke token' }).click();
    },
    async success(page, fixture) {
      await page.getByRole('dialog', { name: /Revoke/ }).waitFor({ state: 'hidden', timeout: 10_000 }).catch(() => {});
      return {
        ok: fixture.state.revokedTokens.length === 1,
        detail: { revoked: fixture.state.revokedTokens }
      };
    }
  },
  {
    id: 'machine-tools',
    name: 'See which plugins/tools a machine has installed',
    start: 'home',
    async run(page) {
      await page.getByRole('button', { name: /\d+ tools? · \d+ capabilities?/ }).click();
    },
    async success(page) {
      await page.getByRole('heading', { name: 'Tools', exact: true, level: 2 }).waitFor({ timeout: 10_000 });
      const plugin = page.getByText('Hello', { exact: true }).first();
      const tools = await page.locator('.tools-catalogue').count();
      return {
        ok: (await plugin.count()) > 0 && tools > 0,
        detail: { pluginRows: await plugin.count(), catalogue: tools }
      };
    }
  }
];

async function domSummary(page) {
  return page.evaluate(() => {
    const nodes = [...document.querySelectorAll('button, a[href], [role="tab"], [role="dialog"], input, select, summary')];
    return nodes.slice(0, 60).map((el) => {
      const label = (el.getAttribute('aria-label') || el.innerText || el.getAttribute('placeholder') || el.getAttribute('title') || '')
        .trim().replace(/\s+/g, ' ').slice(0, 60);
      return `${el.tagName.toLowerCase()}${el.getAttribute('role') ? `[role=${el.getAttribute('role')}]` : ''} "${label}"`;
    });
  });
}

async function main() {
  const executablePath = findChromium();
  if (!existsSync(executablePath)) throw new Error(`no Chromium at ${executablePath}`);
  const indexHtml = await readIndex();
  await mkdir(SHOTS, { recursive: true });
  await mkdir(ROOT, { recursive: true });

  const fixture = createFixture();
  const { server, base } = await startServer({
    indexHtml,
    state: fixture.state,
    streamRoute: /^\/terminal\/[^/]+\/[^/]+\/stream$/
  });
  console.log(`journey-sim: page at ${base}`);
  console.log(`journey-sim: chromium ${executablePath}`);
  console.log(`journey-sim: clock pinned to ${new Date(NOW).toISOString()}`);

  const { context, page, errors } = await launch({ outDir: ROOT, executablePath });
  await context.addInitScript(COUNTER);
  await context.addInitScript((id) => {
    try {
      localStorage.setItem('summrise.selected.device', id);
    } catch {}
  }, DEVICE.id);
  await installRoutes(page, base, fixture.reply);
  // A failed locator is evidence, not something to wait a minute for.
  page.setDefaultTimeout(15_000);

  const results = [];
  let fatal = null;
  try {
    await signIn(page, base);
    fixture.state.signedIn = true;
    console.log('journey-sim: signed in');

    for (const task of TASKS) {
      if (ONLY && !ONLY.has(task.id)) continue;
      const runs = [];
      for (let attempt = 1; attempt <= ATTEMPTS; attempt += 1) {
        fixture.reset();
        fixture.state.signedIn = true;
        task.setup?.(fixture);
        const errorCount = errors.length;
        await page.goto(`${base}/?task=${task.id}&attempt=${attempt}#${task.start}`, { waitUntil: 'domcontentloaded' });
        await waitForDestination(page, task.start);
        await page.evaluate(() => window.__journey.reset());
        const started = Date.now();
        let success = { ok: false, detail: {} };
        let failure = null;
        try {
          await task.run(page);
          success = await task.success(page, fixture);
        } catch (cause) {
          failure = cause.message;
          const shot = path.join(SHOTS, `${task.id}-attempt${attempt}-fail.png`);
          await page.screenshot({ path: shot, fullPage: false }).catch(() => {});
          success = {
            ok: false,
            detail: { screenshot: shot, dom: await domSummary(page).catch(() => []) }
          };
        }
        const steps = await page.evaluate(() => window.__journey.steps);
        const finalShot = path.join(SHOTS, `${task.id}-attempt${attempt}.png`);
        await page.screenshot({ path: finalShot }).catch(() => {});
        const taskErrors = errors.slice(errorCount);
        runs.push({
          attempt,
          steps: steps.length,
          success: success.ok,
          stepList: stepText(steps),
          detail: success.detail,
          screenshot: finalShot,
          failure,
          consoleErrors: taskErrors,
          elapsedMs: Date.now() - started
        });
        console.log(
          `journey-sim: ${task.id} attempt ${attempt}: ${steps.length} steps, ` +
            `${success.ok ? 'success' : 'FAILED'}${failure ? ` (${failure.split('\n')[0].slice(0, 120)})` : ''}`
        );
      }
      const stable = runs.every((run) => run.steps === runs[0].steps);
      const verdict = runs.every((run) => run.success) && runs[0].steps <= BUDGET ? 'PASS' : 'FAIL';
      results.push({
        id: task.id,
        name: task.name,
        start: task.start,
        budget: BUDGET,
        steps: runs[0].steps,
        stable,
        verdict,
        extra: task.extra ?? null,
        fix: task.fix ?? null,
        runs
      });
    }
  } catch (cause) {
    fatal = cause.stack ?? String(cause);
    console.error('journey-sim: fatal:', fatal);
  } finally {
    await context.close().catch(() => {});
    server.close();
  }

  const report = {
    generatedAt: new Date().toISOString(),
    baseline: {
      commit: process.env.JOURNEY_COMMIT ?? '718fe1a2',
      version: '2.0.50',
      pageHtmlBytes: indexHtml.length
    },
    conventions: {
      step: 'one click, one tab switch, one select change, or one Enter that submits; typing is free',
      budget: `DESIGN-CONSTITUTION C2: high-frequency task at most ${BUDGET} steps`,
      counter: 'injected with addInitScript; descriptors are recorded by the page',
      fixture: 'loopback HTTP/MCP stub: no real device executes anything'
    },
    tasks: results,
    consoleErrors: errors,
    unhandledRequests: fixture.state.unhandled,
    fatal
  };
  await writeFile(RESULTS, JSON.stringify(report, null, 2) + '\n');
  console.log(`journey-sim: wrote ${RESULTS}`);
  if (fatal) process.exitCode = 1;
}

await main();
