// AX-tree helper for browser-gate (r48 pilot, opt-in via CONSOLE_GATE_AX=1).
// Lazy CDP session (none when flag off); <=5 snapshots/leg; 10 s snapshot timeout.
import { appendFile, mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
export const AX_ENABLED = process.env.CONSOLE_GATE_AX === '1';
const MAX_PER_LEG = 5, TIMEOUT_MS = 10_000;
const collapse = (s) => String(s ?? '').replace(/\s+/g, ' ').trim();
const axValue = (v) => (v && typeof v === 'object' && 'value' in v ? v.value : v ?? '');
function propsOf(node) {
  const props = {};
  for (const p of node.properties ?? []) { const v = axValue(p.value); if (v !== '' && v !== undefined) props[p.name] = v; }
  return props;
}
// Normalize CDP nodes (names collapsed, props indexed, role paths). Ignored kept.
export function normalizeAxTree(rawNodes) {
  const nodes = rawNodes.map((n) => ({
    nodeId: n.nodeId, parentId: n.parentId ?? null, childIds: n.childIds ?? [],
    role: collapse(axValue(n.role)), name: collapse(axValue(n.name)),
    description: collapse(axValue(n.description)), value: axValue(n.value), props: propsOf(n),
    ignored: n.ignored === true, ignoredReasons: (n.ignoredReasons ?? []).map((r) => collapse(r.name ?? r)), path: ''
  }));
  const byId = new Map(nodes.map((n) => [n.nodeId, n])), seenAt = new Map();
  for (const n of nodes) {
    const k = `${n.parentId}:${n.role}`, i = seenAt.get(k) ?? 0; seenAt.set(k, i + 1); n._seg = `${n.role || '?'}[${i}]`;
  }
  for (const n of nodes) {
    const parts = []; let cur = n, guard = 0;
    while (cur && guard++ < 64) { parts.unshift(cur._seg); cur = cur.parentId ? byId.get(cur.parentId) : null; }
    n.path = parts.join(' > ');
  }
  return nodes;
}
export const axFind = (nodes, { role, name } = {}) =>
  nodes.filter((n) => (!role || n.role === role) && (name === undefined || n.name === collapse(name)));
// RootWebArea always reports focused:true; the real stop is the first focused non-root node.
export const axFocused = (nodes) => nodes.find((n) => n.props.focused === true && n.role !== 'RootWebArea') ?? null;
export function axDescendants(nodes, root) {
  const byId = new Map(nodes.map((n) => [n.nodeId, n])), out = [], seen = new Set(), q = [...(root.childIds ?? [])];
  while (q.length) { const id = q.shift(); if (seen.has(id) || !byId.has(id)) continue; seen.add(id); const n = byId.get(id); out.push(n); q.push(...n.childIds); }
  return out;
}
export function createAxClient(page, outDir, executable = '') {
  let session = null; const counts = new Map(), summary = [];
  const fail = (m) => { throw new Error(`ax: ${m}`); };
  async function ensureSession() {
    if (session) return session;
    try { session = await page.context().newCDPSession(page); await session.send('Accessibility.enable'); }
    catch (e) { fail(`CDP Accessibility unavailable for executable ${executable || '(playwright chromium)'}: ${e.message}`); }
    return session;
  }
  async function snapshot(leg, file) {
    const count = (counts.get(leg) ?? 0) + 1;
    if (count > MAX_PER_LEG) fail(`snapshot budget exceeded for ${leg} (> ${MAX_PER_LEG})`);
    counts.set(leg, count);
    const cdp = await ensureSession(), started = Date.now();
    let raw;
    try {
      raw = await Promise.race([cdp.send('Accessibility.getFullAXTree'),
        new Promise((_, rej) => setTimeout(() => rej(new Error('timed out')), TIMEOUT_MS))]);
    } catch (e) { fail(`${leg} getFullAXTree failed: ${e.message}`); }
    const durationMs = Date.now() - started, all = normalizeAxTree(raw.nodes ?? []);
    const pruned = all.filter((n) => !n.ignored && n.props.uninteresting !== true);
    const dir = path.join(outDir, 'ax'); await mkdir(dir, { recursive: true });
    const lines = pruned.map((n) => JSON.stringify({ leg, ts: Date.now(), role: n.role, name: n.name,
      description: n.description, value: typeof n.value === 'string' ? n.value : '', props: n.props, path: n.path })).join('\n') + '\n';
    await appendFile(path.join(dir, file), lines);
    const entry = { leg, file, ts: Date.now(), nodeCount: all.length, prunedCount: pruned.length,
      ignoredCount: all.filter((n) => n.ignored).length,
      uninterestingCount: all.filter((n) => n.props.uninteresting === true).length,
      bytes: Buffer.byteLength(lines), durationMs };
    summary.push(entry);
    return { all, pruned, entry };
  }
  async function flushSummary() {
    const dir = path.join(outDir, 'ax'); await mkdir(dir, { recursive: true });
    await writeFile(path.join(dir, 'summary.json'), JSON.stringify({ snapshots: summary, totalSnapshots: summary.length }, null, 2) + '\n');
  }
  async function close() {
    if (!session) return;
    try { await session.send('Accessibility.disable'); } catch {}
    try { await session.detach(); } catch {}
    session = null;
  }
  return { snapshot, flushSummary, close, summary };
}
