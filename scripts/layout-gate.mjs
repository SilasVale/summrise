// The layout gate: every page in a directory, at every width, must fit the window — and now every
// live surface in the responsive matrix, at every width and height, must satisfy the same invariants.
//
// Two modes:
//
//   static directory (legacy callers unchanged; adds all the invariant checks):
//     node scripts/layout-gate.mjs /tmp/panel-pages 390 1280
//     node scripts/layout-gate.mjs landing/public 390 768 1280
//
//   live surfaces (18 URLs from .superpowers/sdd/round36-release/ux-responsive-matrix.md):
//     node scripts/layout-gate.mjs --urls
//     node scripts/layout-gate.mjs --urls --surface 'Device/Tools' -w 1440 --height 1080
//     node scripts/layout-gate.mjs --url http://127.0.0.1:18092/panel -w 390
//
// `--surface` / `--url` / `-w` / `--height` make one cell runnable for debugging. PANEL_BASE_URL and
// CONSOLE_BASE_URL point the 18 surfaces at another build. `--json <file>` writes every cell's
// measured result; LAYOUT_SHOTS sets the failure-screenshot directory; LAYOUT_DEBUG prints the full
// probe (all violations, not just the displayed first four).
//
// Exits 1 on a failure, 2 on bad arguments or when no Chromium is found.
import { existsSync, mkdirSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// ---------------------------------------------------------------------------
// Command line. Positional form stays exactly what older CI/docs call.
// ---------------------------------------------------------------------------
const DEFAULT_WIDTHS = [320, 390, 768, 1024, 1280, 1440, 1920, 2015];
const DEFAULT_HEIGHTS = [844, 1080];
const panelBase = process.env.PANEL_BASE_URL || "http://127.0.0.1:18092";
const consoleBase = process.env.CONSOLE_BASE_URL || "http://127.0.0.1:18197";

// Five panel + thirteen console = the 18 surfaces measured by the responsive matrix. The landing
// page is a static directory in this repo and is still driven by the legacy positional form.
const SURFACES = [
  { lane: "panel", name: "/panel", url: `${panelBase}/panel` },
  { lane: "panel", name: "?view=work", url: `${panelBase}/panel?view=work` },
  { lane: "panel", name: "?view=live", url: `${panelBase}/panel?view=live` },
  { lane: "panel", name: "?view=machine", url: `${panelBase}/panel?view=machine` },
  { lane: "panel", name: "/activity", url: `${panelBase}/activity` },
  { lane: "console", name: "Overview", url: `${consoleBase}/#home` },
  { lane: "console", name: "Machines", url: `${consoleBase}/#machines` },
  { lane: "console", name: "Activity", url: `${consoleBase}/#activity` },
  { lane: "console", name: "Access", url: `${consoleBase}/#access` },
  { lane: "console", name: "Device/Overview", url: `${consoleBase}/#device/overview` },
  { lane: "console", name: "Device/Terminal", url: `${consoleBase}/#device/terminal` },
  { lane: "console", name: "Device/Screen", url: `${consoleBase}/#device/screen` },
  { lane: "console", name: "Device/Screen-browser", url: `${consoleBase}/#device/screen/browser` },
  { lane: "console", name: "Device/Files", url: `${consoleBase}/#device/files` },
  { lane: "console", name: "Device/Runs", url: `${consoleBase}/#device/runs` },
  { lane: "console", name: "Device/Tools", url: `${consoleBase}/#device/tools` },
  { lane: "console", name: "Device/Memory", url: `${consoleBase}/#device/memory` },
  { lane: "console", name: "Device/Machine", url: `${consoleBase}/#device/machine` }
];

function usage(code = 2) {
  console.error(
    [
      "usage:",
      "  node scripts/layout-gate.mjs <pages-dir> [width ...]",
      "  node scripts/layout-gate.mjs --urls [--surface <name>] [-w <width>] [--height <height>]",
      "  node scripts/layout-gate.mjs --url <url> [-w <width>] [--height <height>]",
      "flags: -w/--width, --height, -s/--surface (repeatable), --url (repeatable),",
      "       --json <file>, -v/--verbose, LAYOUT_SHOTS=<dir>, LAYOUT_VIEWPORT_HEIGHT=<h>"
    ].join("\n")
  );
  process.exit(code);
}

const argv = process.argv.slice(2);
const opts = {
  pagesDir: null,
  widths: [],
  heights: [],
  surfaces: [],
  urls: [],
  live: false,
  json: null,
  verbose: false
};
for (let i = 0; i < argv.length; i += 1) {
  const arg = argv[i];
  if (arg === "--urls") {
    opts.live = true;
  } else if (arg === "-w" || arg === "--width") {
    const value = Number(argv[++i]);
    if (!Number.isInteger(value) || value <= 0) usage();
    opts.widths.push(value);
  } else if (arg === "--height" || arg === "-H") {
    const value = Number(argv[++i]);
    if (!Number.isInteger(value) || value <= 0) usage();
    opts.heights.push(value);
  } else if (arg === "-s" || arg === "--surface") {
    const value = argv[++i];
    if (!value) usage();
    opts.surfaces.push(value);
    opts.live = true;
  } else if (arg === "--url") {
    const value = argv[++i];
    if (!value || !/^https?:\/\//.test(value)) usage();
    opts.urls.push(value);
    opts.live = true;
  } else if (arg === "--json") {
    opts.json = argv[++i];
    if (!opts.json) usage();
  } else if (arg === "-v" || arg === "--verbose") {
    opts.verbose = true;
  } else if (arg === "--help" || arg === "-h") {
    usage(0);
  } else if (/^\d+$/.test(arg)) {
    opts.widths.push(Number(arg));
  } else if (!opts.pagesDir) {
    opts.pagesDir = arg;
  } else {
    usage();
  }
}

let cells;
if (opts.live) {
  let selected = SURFACES;
  if (opts.surfaces.length) {
    selected = SURFACES.filter((surface) =>
      opts.surfaces.some(
        (wanted) =>
          surface.name.toLowerCase().includes(wanted.toLowerCase()) ||
          `${surface.lane}/${surface.name}`.toLowerCase().includes(wanted.toLowerCase())
      )
    );
    if (selected.length === 0) {
      console.error(`no surface matches: ${opts.surfaces.join(", ")}`);
      process.exit(2);
    }
  }
  cells = selected.map((surface) => ({ ...surface }));
  for (const url of opts.urls) cells.push({ lane: "url", name: url, url });
  if (opts.widths.length === 0) opts.widths = [...DEFAULT_WIDTHS];
  if (opts.heights.length === 0) opts.heights = [...DEFAULT_HEIGHTS];
} else {
  if (!opts.pagesDir) usage();
  if (opts.widths.length === 0) usage();
  const legacyHeight = Number(process.env.LAYOUT_VIEWPORT_HEIGHT || 900);
  opts.heights = opts.heights.length ? opts.heights : [legacyHeight];
  cells = [];
}

// ---------------------------------------------------------------------------
// Browser. Ask which Chromium this machine ships: CI has google-chrome, a developer box may have
// chromium. CHROME is the explicit escape hatch.
// ---------------------------------------------------------------------------
const which = (name) => {
  const attempt = spawnSync(name, ["--version"], { stdio: "ignore" });
  return attempt.status === 0 ? name : null;
};
const chrome = [process.env.CHROME, "google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]
  .filter(Boolean)
  .map(which)
  .find(Boolean);
if (!chrome) {
  console.error("no Chromium found (set CHROME=/path/to/chrome)");
  process.exit(2);
}
const profile = mkdtempSync(join(tmpdir(), "console-layout-"));
const browser = spawn(
  chrome,
  [
    "--headless=new",
    "--disable-gpu",
    "--no-sandbox",
    "--disable-dev-shm-usage",
    "--hide-scrollbars",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    "about:blank"
  ],
  { stdio: ["ignore", "ignore", "pipe"] }
);
let browserError = "";
browser.stderr.on("data", (chunk) => {
  browserError += chunk.toString();
  if (browserError.length > 4000) browserError = browserError.slice(-4000);
});

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function debugPort() {
  for (let attempt = 0; attempt < 150; attempt += 1) {
    try {
      const text = await import("node:fs").then((fs) =>
        fs.readFileSync(join(profile, "DevToolsActivePort"), "utf8")
      );
      return Number(text.split("\n")[0]);
    } catch {
      await sleep(100);
    }
  }
  console.error("the browser never opened its debugging port");
  console.error(`chrome: ${chrome} exit=${browser.exitCode ?? "running"}`);
  if (browserError.trim()) console.error(browserError.trim().slice(-1500));
  process.exit(2);
}

const port = await debugPort();
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = targets.find((target) => target.type === "page");
const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  socket.onopen = resolve;
  socket.onerror = reject;
});

let next = 0;
const pending = new Map();
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
};
const send = (method, params = {}) =>
  new Promise((resolve) => {
    const id = (next += 1);
    pending.set(id, resolve);
    socket.send(JSON.stringify({ id, method, params }));
  });

// ---------------------------------------------------------------------------
// The probe. Self-contained so `toString()` makes the exact same function runnable in the page and
// reviewable here. The first five measurements are the original gate, byte-for-byte in behaviour;
// the rest are the ten invariants from ux-responsive-matrix.md.
// ---------------------------------------------------------------------------
function layoutProbe() {
  const w = window.innerWidth;
  const ih = window.innerHeight;
  // The tap-target invariant is a touch rule (320/390/768 in the matrix). Counts are recorded at
  // every width; only touch-width counts fail the cell.
  const TOUCH_MAX_WIDTH = 768;
  const doc = document.documentElement;
  const body = document.body;
  const style = (el) => getComputedStyle(el);
  const selector = (el) =>
    el.tagName.toLowerCase() +
    (el.id ? "#" + el.id : "") +
    (typeof el.className === "string" && el.className.trim()
      ? "." + el.className.trim().split(/\s+/)[0]
      : "");
  const box = (r) => ({
    x: Math.round(r.left),
    y: Math.round(r.top),
    w: Math.round(r.width),
    h: Math.round(r.height),
    right: Math.round(r.right),
    bottom: Math.round(r.bottom)
  });
  const zeroClip = (el) => {
    for (let a = el; a; a = a.parentElement) {
      const s = style(a);
      if (s.clip && s.clip.startsWith("rect(0px, 0px, 0px, 0px)")) return true;
    }
    return false;
  };
  // One visibility rule for every check instead of a different ad-hoc filter per check. A closed
  // <details> hides its disclosure body (only the summary is rendered), and a fixed layer parked
  // wholly off screen — the console's unfocused skip link, an off-canvas drawer — is inert until
  // something brings it in. Neither is visible body text and neither may raise a layout failure.
  const visible = (el) => {
    for (let a = el; a; a = a.parentElement) {
      const s = style(a);
      if (s.display === "none" || s.visibility === "hidden" || Number(s.opacity) === 0) return false;
      if (a !== el && a.tagName === "DETAILS" && !a.open) return false;
    }
    if (zeroClip(el)) return false;
    if (style(el).position === "fixed") {
      const r = el.getBoundingClientRect();
      if (r.bottom <= 0 || r.top >= ih || r.right <= 0 || r.left >= w) return false;
    }
    return true;
  };

  // ORIGINAL: the shell gives the content pane its own scroll box, so a too-wide card does not widen
  // the document — it raises a horizontal scrollbar inside the pane. Both are the same failure.
  const panes = [];
  document.querySelectorAll("*").forEach((el) => {
    if (!visible(el)) return;
    const cs = style(el);
    if (cs.overflowX !== "auto" && cs.overflowX !== "scroll") return;
    const over = el.scrollWidth - el.clientWidth;
    if (over > 1) {
      const name =
        el.tagName.toLowerCase() +
        (el.id ? "#" + el.id : "") +
        (el.className ? "." + String(el.className).split(" ")[0] : "");
      panes.push(name + " +" + over);
    }
  });
  // ORIGINAL: an element that neither the window nor any scroll box can reach is clipped content.
  const clipped = [];
  const hiddenBox = (node) => {
    for (let a = node; a; a = a.parentElement) {
      const cs = style(a);
      if (cs.clip && cs.clip.startsWith("rect(0px, 0px, 0px, 0px)")) return true;
    }
    return false;
  };
  const edge = (el) => {
    for (let a = el.parentElement; a; a = a.parentElement) {
      const cs = style(a);
      if (hiddenBox(a)) continue;
      const o = cs.overflowX;
      if (o === "auto" || o === "scroll") return null;
      if (o === "hidden" || o === "clip") return a.getBoundingClientRect().right;
    }
    return w;
  };
  document.querySelectorAll("*").forEach((el) => {
    if (!visible(el) || style(el).position === "fixed") return;
    const r = el.getBoundingClientRect();
    if (r.width <= 0) return;
    const limit = edge(el);
    if (limit !== null && r.right > limit + 1) {
      clipped.push(
        el.tagName.toLowerCase() +
          (el.id ? "#" + el.id : "") +
          " right=" +
          Math.round(r.right) +
          " limit=" +
          Math.round(limit)
      );
    }
  });
  const docOverflow = doc.scrollWidth > w + 1;

  // ORIGINAL: one block must not swallow the page, and a box must hold its flow children.
  const spill = [];
  document.querySelectorAll("*").forEach((el) => {
    const cs = style(el);
    if (!visible(el) || cs.overflow !== "visible") return;
    const bounds = el.getBoundingClientRect();
    if (bounds.height <= 0) return;
    // Start at -Infinity, not 0: a childless box whose own bottom is above the viewport (an
    // unfocused fixed skip link) has no flow child and therefore cannot spill at all. Starting at
    // 0 fabricated `spill=a.skip-link by 20` in every console cell.
    let bottom = -Infinity;
    for (const child of el.children) {
      const s = style(child);
      if (s.position === "absolute" || s.position === "fixed") continue;
      if (!visible(child)) continue;
      const r = child.getBoundingClientRect();
      if (r.height > 0) bottom = Math.max(bottom, r.bottom);
    }
    if (bottom > bounds.bottom + 4) {
      const cls = String(el.className || "")
        .trim()
        .replace(/\s+/g, ".");
      spill.push(el.tagName.toLowerCase() + (cls ? "." + cls : "") + " by " + Math.round(bottom - bounds.bottom));
    }
  });
  const tall = [];
  document.querySelectorAll("pre, img, blockquote, .code-block").forEach((el) => {
    if (!visible(el)) return;
    const r = el.getBoundingClientRect();
    if (r.height > ih * 2) {
      const cls = String(el.className || "")
        .trim()
        .replace(/\s+/g, ".");
      tall.push(el.tagName.toLowerCase() + (cls ? "." + cls : "") + " h=" + Math.round(r.height));
    }
  });

  // INVARIANT 1: both the document and the body must fit the viewport.
  const bodyOverflow = body.scrollWidth > body.clientWidth + 1;

  // INVARIANT 2: right edge <= innerWidth + 1 and left edge >= -1, for every visible element.
  // Unlike the legacy `clipped` check this does not exempt horizontally scrollable ancestors: the
  // matrix reported their children as viewport overflow (O) as well as a pane overflow (P).
  const edges = [];
  document.querySelectorAll("*").forEach((el) => {
    if (!visible(el) || style(el).position === "fixed") return;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return;
    // A skip link parked at left:-9999px (landing) is intentionally off screen; the sweep excluded
    // it too. Buttons scrolled out of a horizontal pane are still reported below.
    if (el.tagName === "A" && String(el.getAttribute("href") || "").startsWith("#") && r.right <= 0) return;
    if (r.right > w + 1 || r.left < -1) {
      edges.push({
        sel: selector(el),
        box: box(r),
        right: Math.round(r.right),
        left: Math.round(r.left)
      });
    }
  });

  // INVARIANT 4: one-character-per-line text. A collapsed sidebar label has a 1px box and a stack
  // of glyph-width ranges; ordinary wrapped prose has wide ranges and a wide parent box.
  const vertical = [];
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  let textNode;
  while ((textNode = walker.nextNode())) {
    const text = String(textNode.nodeValue || "").trim();
    if (text.length < 4) continue;
    const parent = textNode.parentElement;
    if (!parent || !visible(parent)) continue;
    if (parent.closest('pre, code, .xterm, textarea, [aria-hidden="true"], [role="presentation"]')) continue;
    const fontSize = parseFloat(style(parent).fontSize) || 16;
    const range = document.createRange();
    range.selectNodeContents(textNode);
    const rects = Array.from(range.getClientRects()).filter((r) => r.width > 0 && r.height > 0);
    if (rects.length < Math.min(text.length, 3)) continue;
    if (!rects.every((r) => r.width <= 1.6 * fontSize)) continue;
    let stacked = true;
    for (let i = 1; i < rects.length; i += 1) {
      if (rects[i].top < rects[i - 1].bottom - 1) {
        stacked = false;
        break;
      }
    }
    if (!stacked) continue;
    const parentBox = parent.getBoundingClientRect();
    if (parentBox.width > 2.6 * fontSize) continue;
    vertical.push({
      sel: selector(parent),
      text: text.slice(0, 30),
      lines: rects.length,
      maxLineWidth: Math.round(Math.max(...rects.map((r) => r.width))),
      box: box(parentBox)
    });
  }

  // INVARIANT 5: overlapping rendered text runs. Leaf text elements only, ranges clamped to their
  // element box, ancestor/descendant pairs and hidden overlays excluded.
  const leaves = [];
  document.querySelectorAll("*").forEach((el) => {
    if (el.children.length) return;
    const text = (el.textContent || "").trim();
    if (text.length < 2 || !visible(el)) return;
    if (el.closest('[aria-hidden="true"], pre, code, .xterm, details:not([open])')) return;
    const bounds = el.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0 || bounds.bottom <= 0 || bounds.top >= ih) return;
    const range = document.createRange();
    range.selectNodeContents(el);
    const elementBox = box(bounds);
    for (const r of range.getClientRects()) {
      const left = Math.max(r.left, bounds.left);
      const top = Math.max(r.top, bounds.top);
      const right = Math.min(r.right, bounds.right);
      const bottom = Math.min(r.bottom, bounds.bottom);
      if (right - left > 0 && bottom - top > 0 && leaves.length < 300) {
        leaves.push({ el, text: text.slice(0, 30), r: { left, top, right, bottom }, box: elementBox });
      }
    }
  });
  const overlaps = [];
  for (let i = 0; i < leaves.length; i += 1) {
    for (let j = i + 1; j < leaves.length; j += 1) {
      const a = leaves[i];
      const b = leaves[j];
      if (a.el === b.el || a.el.contains(b.el) || b.el.contains(a.el)) continue;
      const ix = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left);
      const iy = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      if (ix > 3 && iy > 3 && ix * iy > 30) {
        overlaps.push({
          sel: selector(a.el) + " x " + selector(b.el),
          text: a.text,
          box: a.box,
          ix: Math.round(ix),
          iy: Math.round(iy),
          area: Math.round(ix * iy)
        });
      }
    }
  }

  // INVARIANT 6: tap targets. No implicit exemptions — nudge buttons, segmented buttons and summaries
  // have all been measured below 40px by the sweep.
  const TAP_SELECTOR =
    'a[href],button,[role="button"],input:not([type="hidden"]),select,textarea,summary,[role="tab"],[role="link"]';
  const taps = [];
  document.querySelectorAll(TAP_SELECTOR).forEach((el) => {
    if (!visible(el) || el.closest('[aria-hidden="true"]')) return;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return;
    if (r.bottom <= 0 || r.top >= ih) return;
    if (r.width >= 40 && r.height >= 40) return;
    taps.push({
      sel: selector(el),
      text: (el.textContent || "").trim().slice(0, 30),
      w: Math.round(r.width),
      h: Math.round(r.height),
      box: box(r)
    });
  });

  const tapBad = w <= TOUCH_MAX_WIDTH && taps.length > 0;

  // INVARIANT 7: the content column must exist and use 50%-102% of the viewport.
  const main = document.querySelector('main, #content, [role="main"]');
  let column = null;
  if (main && visible(main)) {
    const r = main.getBoundingClientRect();
    column = {
      sel: "main " + selector(main),
      w: Math.round(r.width),
      ratio: Math.round((r.width / w) * 1000) / 1000
    };
  }
  const columnBad = !column || column.ratio < 0.5 || column.ratio > 1.02;

  // DESTINATION FACTS: the page's own heading, the current markers and the visible nav inventory.
  // A console shell mounts several navigation landmarks (rail, phone bar, Device tab strip,
  // breadcrumb), so "one current marker" is counted per landmark, never per document. The
  // on-screen filter drops the off-canvas phone drawer, so only the bottom bar counts there.
  const consoleSurface = !!(main && main.matches("main[data-ui-surface]"));
  const mainH1 = main ? [...main.querySelectorAll("h1")].filter(visible).length : 0;
  // The rail can be in the DOM but parked off canvas (phone drawer closed); it is not navigation on
  // screen and must not be counted beside the bottom bar.
  const onScreen = (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && r.right > 0 && r.left < w && r.bottom > 0 && r.top < ih;
  };
  const navEls = [...document.querySelectorAll("nav")].filter(visible).filter(onScreen);
  const navs = navEls.map((nav) => ({
    label: nav.getAttribute("aria-label") || "",
    current: [...nav.querySelectorAll('[aria-current="page"]')].filter(visible).length,
    destinations: [...nav.querySelectorAll("[data-destination]")].filter(visible).map((el) => el.getAttribute("data-destination"))
  }));
  const current = [...document.querySelectorAll('[aria-current="page"]')].filter(visible)
    .filter((el) => navEls.includes(el.closest("nav")));
  const destinationNavs = navs.filter((nav) => nav.label === "Destinations" || nav.label === "Primary tabs");
  const navigationBad = consoleSurface && (
    mainH1 !== 1 ||
    navs.some((nav) => nav.current > 1) ||
    current.length < 1 ||
    // The rail and the phone bar are never both on screen: one destination navigation at a time.
    destinationNavs.length !== 1 ||
    // A destination control is rendered by exactly one visible group.
    new Set(navs.flatMap((nav) => nav.destinations)).size !== navs.flatMap((nav) => nav.destinations).length
  );

  // INVARIANT 8: images must not be blown up or stretched, canvases must not be CSS-resized.
  const images = [];
  document.querySelectorAll("img, canvas").forEach((el) => {
    if (!visible(el)) return;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return;
    if (el.tagName === "IMG" && el.naturalWidth > 0 && el.naturalHeight > 0) {
      const scale = Math.max(r.width / el.naturalWidth, r.height / el.naturalHeight);
      const naturalRatio = el.naturalWidth / el.naturalHeight;
      const drift = Math.abs(naturalRatio - r.width / r.height) / naturalRatio;
      if (scale > 1.5 || drift > 0.12) {
        images.push({
          sel: selector(el),
          kind: "scale/drift",
          scale: Math.round(scale * 1000) / 1000,
          drift: Math.round(drift * 1000) / 1000,
          box: box(r)
        });
      }
    } else if (el.tagName === "CANVAS") {
      const attrW = Number(el.getAttribute("width"));
      const attrH = Number(el.getAttribute("height"));
      if (
        Number.isFinite(attrW) &&
        Number.isFinite(attrH) &&
        (Math.abs(attrW - r.width) > 2 || Math.abs(attrH - r.height) > 2)
      ) {
        images.push({
          sel: selector(el),
          kind: "canvas",
          attr: [attrW, attrH],
          css: [Math.round(r.width), Math.round(r.height)],
          box: box(r)
        });
      }
    }
  });

  const violations = {
    doc: docOverflow,
    body: bodyOverflow,
    panes: panes.length > 0,
    clipped: clipped.length > 0,
    tall: tall.length > 0,
    spill: spill.length > 0,
    edges: edges.length > 0,
    vertical: vertical.length > 0,
    overlaps: overlaps.length > 0,
    taps: tapBad,
    column: columnBad,
    navigation: navigationBad,
    images: images.length > 0,
    any:
      docOverflow ||
      bodyOverflow ||
      panes.length > 0 ||
      clipped.length > 0 ||
      tall.length > 0 ||
      spill.length > 0 ||
      edges.length > 0 ||
      vertical.length > 0 ||
      overlaps.length > 0 ||
      tapBad ||
      columnBad ||
      navigationBad ||
      images.length > 0
  };
  return JSON.stringify({
    width: w,
    height: ih,
    docOverflow,
    scrollWidth: doc.scrollWidth,
    h1: document.querySelectorAll("h1").length,
    // The original gate's `overflow` field keeps its original meaning for older callers.
    overflow: docOverflow || panes.length > 0 || clipped.length > 0 || tall.length > 0 || spill.length > 0,
    panes: panes.slice(0, 4),
    panesAll: panes,
    clipped: clipped.slice(0, 4),
    clippedAll: clipped,
    tall: tall.slice(0, 4),
    tallAll: tall,
    spill: spill.slice(0, 4),
    spillAll: spill,
    bodyOverflow,
    bodyScrollWidth: body.scrollWidth,
    bodyClientWidth: body.clientWidth,
    edges: edges.slice(0, 8),
    edgesAll: edges,
    vertical: vertical.slice(0, 8),
    verticalAll: vertical,
    overlaps: overlaps.slice(0, 8),
    overlapsAll: overlaps,
    taps: taps.slice(0, 8),
    tapsAll: taps,
    column,
    columnBad,
    console: consoleSurface,
    mainH1,
    ariaCurrent: { count: current.length, values: current.map((el) => el.getAttribute("aria-current")) },
    navs,
    images: images.slice(0, 8),
    imagesAll: images,
    violations
  });
}

const probe = `(${layoutProbe.toString()})()`;

await send("Page.enable");
const shots = process.env.LAYOUT_SHOTS || "";
const shotDir = shots || mkdtempSync(join(tmpdir(), "layout-failure-"));
mkdirSync(shotDir, { recursive: true });

// Static pages. Created once, reused for every width.
const pagesDir = opts.pagesDir ? resolve(opts.pagesDir) : null;
let pages = [];
if (pagesDir) {
  if (!existsSync(pagesDir)) {
    console.error(`no such directory: ${pagesDir}`);
    process.exit(2);
  }
  pages = readdirSync(pagesDir)
    .filter((name) => name.endsWith(".html"))
    .sort();
  if (pages.length === 0) {
    console.error(`no pages in ${pagesDir}`);
    process.exit(2);
  }
}

const describe = (items) =>
  items
    .slice(0, 4)
    .map((item) => {
      const b = item.box;
      const where = b ? `${b.x},${b.y} ${b.w}x${b.h}` : `${item.w || 0}x${item.h || 0}`;
      return `${item.sel}[${where}]`;
    })
    .join(",") + (items.length > 4 ? ` +${items.length - 4}` : "");

let failures = 0;
const records = [];
for (const width of opts.widths) {
  for (const height of opts.heights) {
    for (const surface of cells.length ? cells : pages.map((name) => ({ lane: "static", name, url: null }))) {
      const label = surface.url ? `${surface.lane}/${surface.name}` : surface.name.replace(/\.html$/, "");
      await send("Emulation.setDeviceMetricsOverride", {
        width,
        // The measurement viewport is set per cell; the legacy default remains 900 for static pages.
        height,
        deviceScaleFactor: 1,
        // `mobile: true` hands layout to the page's meta viewport, which measures a 1200px element as
        // a 1208px viewport at width 390. The gate measures the CSS viewport it asked for.
        mobile: false
      });
      const url = surface.url || pathToFileURL(join(realpathSync(pagesDir), surface.name)).href;
      const navigation = await send("Page.navigate", { url });
      if (navigation.result && navigation.result.errorText) {
        failures += 1;
        console.log(`FAIL ${label} @${width}x${height}: ${navigation.result.errorText} (${url})`);
        records.push({ lane: surface.lane, surface: label, url, width, height, ok: false, note: "navigation" });
        continue;
      }
      // The evaluation must land in the new document, after layout: a fixed sleep raced the load and
      // measured the previous page's viewport.
      for (let attempt = 0; attempt < 40; attempt += 1) {
        const ready = await send("Runtime.evaluate", {
          expression: "document.readyState",
          returnByValue: true
        });
        if (ready.result.result.value === "complete") break;
        await sleep(50);
      }
      await send("Runtime.evaluate", {
        expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))",
        awaitPromise: true
      });
      // A hash route on the console swaps React state without a document load. Give it a paint, then
      // wait (boundedly) for the content column to mount: readyState is `complete` on the shell long
      // before React has drawn `main`, and measuring the skeleton reported a false missing column.
      if (surface.url) {
        await sleep(120);
        for (let attempt = 0; attempt < 20; attempt += 1) {
          const mounted = await send("Runtime.evaluate", {
            expression: "!!document.querySelector('main, #content, [role=main]')",
            returnByValue: true
          });
          if (mounted.result.result.value === true) break;
          await sleep(50);
        }
      }
      const answer = await send("Runtime.evaluate", { expression: probe, returnByValue: true });
      if (answer.result.exceptionDetails) {
        failures += 1;
        const note = "probe-error " + String(answer.result.exceptionDetails.text || "");
        console.log(`FAIL ${label} @${width}x${height}: ${note}`);
        records.push({ lane: surface.lane, surface: label, url, width, height, ok: false, note });
        continue;
      }
      const result = JSON.parse(answer.result.result.value);
      // The console owns its heading inside `main`; the static landing pages keep the original
      // document-wide count.
      const ok = !result.violations.any && (result.console ? result.mainH1 === 1 : result.h1 === 1);
      const note = [
        result.docOverflow ? `overflow ${result.scrollWidth}>${result.width}` : "",
        result.bodyOverflow ? `body ${result.bodyScrollWidth}>${result.bodyClientWidth}` : "",
        (result.panes || []).length ? `panes=${result.panes.join(",")}` : "",
        (result.clipped || []).length ? `clipped=${result.clipped.join(",")}` : "",
        (result.tall || []).length ? `tall=${result.tall.join(",")}` : "",
        (result.spill || []).length ? `spill=${result.spill.join(",")}` : "",
        (result.edges || []).length ? `O=${describe(result.edges)}` : "",
        (result.vertical || []).length ? `V=${describe(result.vertical)}` : "",
        (result.overlaps || []).length ? `X=${describe(result.overlaps)}` : "",
        result.violations.taps ? `T=${describe(result.taps)}` : "",
        result.columnBad ? `column=${result.column ? result.column.sel + " ratio=" + result.column.ratio : "missing"}` : "",
        (result.images || []).length ? `I=${describe(result.images)}` : "",
        !result.console && result.h1 !== 1 ? `h1=${result.h1}` : "",
        result.console && result.mainH1 !== 1 ? `mainH1=${result.mainH1}` : "",
        result.violations.navigation
          ? `nav=${result.ariaCurrent.count} current; ${result.navs.map((nav) => `${nav.label || "?"}:${nav.current}/${nav.destinations.length}`).join(",")}`
          : ""
      ]
        .filter(Boolean)
        .join(" ");
      let shot = null;
      // Screenshots were opt-in for the old gate; now a failing cell always leaves a picture and
      // the failure line carries its selector and bbox.
      if (shots || !ok) {
        const picture = await send("Page.captureScreenshot", { format: "png" });
        const safe = label.replace(/[^A-Za-z0-9_.-]+/g, "_").replace(/^\/+/, "") || "cell";
        shot = join(shotDir, `${safe}-${width}x${height}.png`);
        writeFileSync(shot, Buffer.from(picture.result.data, "base64"));
      }
      if (process.env.LAYOUT_EVAL && !surface.url && surface.name === process.env.LAYOUT_PAGE) {
        const deep = await send("Runtime.evaluate", {
          expression: process.env.LAYOUT_EVAL,
          returnByValue: true
        });
        console.log(label, width, JSON.stringify(deep.result.result.value));
      }
      if (process.env.LAYOUT_DEBUG || opts.verbose) console.log(label, width, height, JSON.stringify(result));
      if (!ok) {
        failures += 1;
        console.log(`FAIL ${label} @${width}x${height}: ${note}`);
        if (shot) console.log(`SHOT ${shot}`);
      }
      records.push({
        lane: surface.lane,
        surface: label,
        url,
        width,
        height,
        ok,
        note,
        shot,
        violations: result.violations,
        column: result.column,
        mainH1: result.mainH1,
        ariaCurrent: result.ariaCurrent,
        navs: result.navs,
        counts: {
          panes: result.panesAll.length,
          clipped: result.clippedAll.length,
          edges: result.edgesAll.length,
          vertical: result.verticalAll.length,
          overlaps: result.overlapsAll.length,
          taps: result.tapsAll.length,
          images: result.imagesAll.length
        },
        details: {
          panes: result.panesAll,
          edges: result.edgesAll,
          vertical: result.verticalAll,
          overlaps: result.overlapsAll,
          taps: result.tapsAll,
          images: result.imagesAll
        }
      });
    }
  }
}
socket.close();
browser.kill();
try {
  rmSync(profile, { recursive: true, force: true });
} catch {
  // A profile Chrome still holds is the operating system's to clean up; the gate has answered.
}
const total = (cells.length ? cells.length : pages.length) * opts.widths.length * opts.heights.length;
console.log(`${total} cells -> ${failures} failure(s)`);
if (opts.json) writeFileSync(opts.json, JSON.stringify(records, null, 2) + "\n");
process.exit(failures === 0 ? 0 : 1);
