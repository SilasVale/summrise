/**
 * Device-page measurements, deliberately separate from business-state assertions.
 * The driver serializes captureDeviceUiSnapshot.toString(): keep every browser helper inside it.
 * No text, input values, URLs with queries, attributes containing payloads, or environment is returned.
 * A passing result is a bounded DOM audit, not whole-page visual or assistive-technology acceptance.
 */
export function captureDeviceUiSnapshot(options = {}) {
  try {
    const selector = el => {
      const parts = [];
      for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
        const tag = node.localName;
        const siblings = node.parentElement ? [...node.parentElement.children].filter(s => s.localName === tag) : [node];
        parts.unshift(`${tag}:nth-of-type(${siblings.indexOf(node) + 1})`);
      }
      return parts.join('>');
    };
    const rect = el => {
      const r = el.getBoundingClientRect();
      return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height };
    };
    const visuallyHidden = el => {
      for (let node = el; node; node = node.parentElement) {
        const cs = getComputedStyle(node);
        if (cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse' || Number(cs.opacity) === 0) return true;
        if (node.hidden || cs.contentVisibility === 'hidden') return true;
        if (cs.clipPath === 'inset(50%)' || /^rect\(0px,? 0px,? 0px,? 0px\)$/.test(cs.clip)) return true;
        if (node.tagName === 'DETAILS' && !node.open) {
          const summary = [...node.children].find(c => c.tagName === 'SUMMARY');
          if (el !== node && (!summary || (el !== summary && !summary.contains(el)))) return true;
        }
      }
      return false;
    };
    const visible = el => !visuallyHidden(el) && el.getClientRects().length > 0 && rect(el).width > 0 && rect(el).height > 0;
    const layers = el => {
      const result = [];
      for (let node = el; node; node = node.parentElement) {
        const cs = getComputedStyle(node);
        // Preserve image-presence evidence, never a CSS URL that could contain credentials.
        result.unshift({ backgroundColor: cs.backgroundColor, backgroundImage: cs.backgroundImage === 'none' ? 'none' : 'present', opacity: Number(cs.opacity) });
      }
      return result;
    };
    const nonblank = node => !!node && !!node.textContent?.trim();
    const contentName = el => {
      if (el.matches('[aria-hidden="true"],script,style') || getComputedStyle(el).display === 'none') return false;
      if (el.getAttribute('aria-label')?.trim() || (el.matches('img') && el.getAttribute('alt')?.trim())) return true;
      return [...el.childNodes].some(node => node.nodeType === 3 ? !!node.textContent.trim() : node.nodeType === 1 && contentName(node));
    };
    const labelled = el => {
      const refs = (el.getAttribute('aria-labelledby') || '').trim().split(/\s+/).filter(Boolean).map(id => document.getElementById(id));
      const labels = [...(el.labels || [])];
      return {
        named: !!el.getAttribute('aria-label')?.trim() || refs.some(nonblank) || labels.some(contentName)
          || (el.matches('button,summary,a,[role="button"],[role="link"]') && contentName(el))
          || (el.matches('input[type="button"],input[type="submit"],input[type="reset"]') && !!el.value?.trim()),
        visibleLabel: labels.some(label => nonblank(label) && visible(label)) || refs.some(label => nonblank(label) && visible(label)),
      };
    };
    const all = [...document.querySelectorAll('*')];
    const visibleElements = all.filter(visible);
    // The skip link is intentionally clipped until focused; inspect its DOM order without exposing href.
    const skipLink = document.querySelector('a.device-skip');
    const skipHref = skipLink?.getAttribute('href') || '';
    const skipTarget = skipHref.startsWith('#') ? document.getElementById(skipHref.slice(1)) : null;
    const keyboardCandidates = all.filter(el => !el.disabled && !el.closest('[inert]') && el.tabIndex >= 0
      && (visible(el) || el === skipLink));
    const controlElements = visibleElements.filter(el => el.matches('button,input:not([type="hidden"]),select,textarea,summary,a[href],[role="button"],[role="link"]') || (el.hasAttribute('tabindex') && el.tabIndex >= 0));
    const controls = controlElements.map(el => {
      let target = el;
      if (el.matches('input[type="checkbox"],input[type="radio"]') && el.labels?.length) target = [...el.labels].find(visible) || el;
      const name = labelled(el);
      const sizeRequired = el.matches('button,input,select,textarea,summary,.button,.btn,.local-nav a,[role="button"]');
      return {
        selector: selector(el), kind: el.localName, height: rect(target).height, sizeRequired,
        named: name.named, visibleLabel: name.visibleLabel,
        keyboard: el.disabled || (!el.closest('[inert]') && el.tabIndex === 0),
        ariaHidden: !!el.closest('[aria-hidden="true"]'), disabled: !!el.disabled,
      };
    });
    const texts = [];
    for (const el of visibleElements) {
      if (el.matches('script,style,noscript,option,svg,svg *,canvas') || el.closest('.xterm')) continue;
      // aria-hidden glyphs and zero-sized decorative text are not in the accessibility tree:
      // measuring their font size or paint would demand contrast for text no operator can read.
      if (el.closest('[aria-hidden="true"]') || parseFloat(getComputedStyle(el).fontSize) === 0) continue;
      if (![...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())) continue;
      const cs = getComputedStyle(el);
      const important = el.closest('summary,button,[role="button"],[role="status"],[role="alert"],.chip,.receipt,.effects,.enroll-status,.timeline-error,.step-outcome');
      // Secondary context inherits through wrappers; critical actions/status/evidence still win.
      let metadata = !!el.closest('dt,time,small,footer,[data-text-role="meta"],aside.local-sidebar > p.local-scope');
      for (let node = el; node && !important; node = node.parentElement) {
        if (/(?:^|[\s-])(?:meta|hint|eyebrow|label|time|by|holder|caller|dim|note|badge|kind|statusbar)(?:[\s-]|$)/.test(node.getAttribute('class') || '')) metadata = true;
      }
      texts.push({ selector: selector(el), fontSize: parseFloat(cs.fontSize), category: important || !metadata ? 'key' : 'meta', color: cs.color, layers: layers(el) });
    }
    const panes = [];
    const boxes = [];
    const width = document.documentElement.clientWidth;
    const intentionalContainer = el => el.closest('pre,.xterm');
    const addBox = (el, r, includeSelf = false) => {
      const intentionalRoot = intentionalContainer(el), rootRect = intentionalRoot ? rect(intentionalRoot) : r;
      const edges = { limitLeft: 0, limitRight: width, limitTop: null, limitBottom: null };
      let xResolved = false, yResolved = false, xScroll = false;
      for (let node = includeSelf ? el : el.parentElement; node; node = node.parentElement) {
        const cs = getComputedStyle(node), bounds = rect(node);
        if (!xResolved && ['auto', 'scroll', 'hidden', 'clip'].includes(cs.overflowX)) {
          xResolved = true; xScroll = ['auto', 'scroll'].includes(cs.overflowX);
          if (!xScroll) { edges.limitLeft = bounds.left; edges.limitRight = bounds.right; }
        }
        if (!yResolved && ['auto', 'scroll', 'hidden', 'clip'].includes(cs.overflowY)) {
          yResolved = true;
          if (['hidden', 'clip'].includes(cs.overflowY)) { edges.limitTop = bounds.top; edges.limitBottom = bounds.bottom; }
        }
      }
      // A scroll ancestor makes horizontal contents reachable; its pane is measured separately.
      // Vertical clipping remains measurable even within a horizontally scrolling pane.
      if (xScroll) { edges.limitLeft = r.left; edges.limitRight = r.right; }
      boxes.push({ selector: selector(el), left: r.left, right: r.right, top: r.top, bottom: r.bottom, ...edges, intentional: !!intentionalRoot && el !== intentionalRoot, containerLeft: rootRect.left, containerRight: rootRect.right });
    };
    for (const el of visibleElements) {
      if (el.matches('html,body,svg,svg *,canvas')) continue;
      const cs = getComputedStyle(el), r = rect(el);
      const intentionalRoot = intentionalContainer(el);
      const rootRect = intentionalRoot ? rect(intentionalRoot) : null;
      const containerLeft = rootRect?.left ?? r.left, containerRight = rootRect?.right ?? r.right;
      if (cs.overflowX === 'auto' || cs.overflowX === 'scroll') panes.push({ selector: selector(el), clientWidth: el.clientWidth, scrollWidth: el.scrollWidth, intentional: !!intentionalRoot, left: r.left, right: r.right, containerLeft, containerRight });
      addBox(el, r);
      if (!el.closest('.xterm')) for (const node of el.childNodes) {
        if (node.nodeType !== 3 || !node.textContent.trim()) continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        for (const textRect of range.getClientRects()) addBox(el, textRect, true);
      }
    }
    // Ignore only this menu's native closed-content suppression. CSS/HTML/ARIA hiding,
    // inertness and any other closed ancestor remain independent availability failures.
    // This reads computed styles without changing open, style, hidden or any other DOM state.
    const navigationAvailability = (el, disclosure) => {
      const available = { displayed: true, visibility: true, unhidden: true, uninert: true,
        ariaExposed: true, painted: true, unclipped: true, contentVisible: true,
        noOtherClosedDisclosure: true };
      for (let node = el; node; node = node.parentElement) {
        const cs = getComputedStyle(node);
        available.displayed &&= cs.display !== 'none';
        available.visibility &&= !['hidden', 'collapse'].includes(cs.visibility);
        available.unhidden &&= !node.hidden;
        available.uninert &&= !node.hasAttribute('inert');
        available.ariaExposed &&= node.getAttribute('aria-hidden') !== 'true';
        available.painted &&= Number(cs.opacity) > 0;
        available.unclipped &&= cs.clipPath === 'none' && cs.clip === 'auto';
        available.contentVisible &&= cs.contentVisibility !== 'hidden';
        available.noOtherClosedDisclosure &&= node.tagName !== 'DETAILS' || node.open || node === disclosure;
      }
      return available;
    };
    const navigationLink = (link, disclosure) => {
      let path = 'other';
      // View/session presets are query parameters on the same two routes; they still name
      // /panel or /activity as the destination even when a fixture carries ?session=.
      try { const url = new URL(link.href); if (url.origin === location.origin && ['/panel', '/activity'].includes(url.pathname)) path = url.pathname; } catch { /* unknown link stays other */ }
      // Raw textContent would include the aria-hidden icon letter ("OOverview"); the destination
      // label is the same visible-text projection the app-bar check already uses.
      const label = [...link.childNodes]
        .filter(n => n.nodeType === 3 || (n.nodeType === 1 && n.getAttribute('aria-hidden') !== 'true'))
        .map(n => n.textContent).join('').trim();
      return { path, label, current: link.getAttribute('aria-current') === 'page', visible: visible(link),
        named: labelled(link).named, keyboard: link.tabIndex === 0 && !link.closest('[inert],[aria-hidden="true"]'),
        availability: navigationAvailability(link, disclosure) };
    };
    const nav = [...document.querySelectorAll('aside.local-sidebar > nav.local-nav,details.local-mobile-menu > nav.local-nav')].filter(visible).map(el => ({
      selector: selector(el), kind: el.parentElement.matches('details.local-mobile-menu') ? 'mobile' : 'desktop',
      named: ['Machine navigation', 'Local navigation'].includes(el.getAttribute('aria-label')), links: [...el.querySelectorAll('a[href]')].map(link => navigationLink(link, el.parentElement)),
    }));
    // Owned closed links retain structural/current-route/availability facts, separately from
    // visible navigation. Every phone fixture is also keyboard-opened and audited AFTER its
    // default-closed screenshot; the live interaction retains both actual route crossings.
    const navigationMenus = [...document.querySelectorAll('details.local-mobile-menu')].filter(visible).map(menu => {
      const summary = [...menu.children].find(el => el.tagName === 'SUMMARY');
      const ownedNavs = [...menu.children].filter(el => el.matches('nav.local-nav'));
      const ownedNav = ownedNavs.length === 1 ? ownedNavs[0] : null;
      return { selector: selector(menu), open: menu.open,
        ownsNav: !!ownedNav && menu.firstElementChild === summary,
        summaryVisible: !!summary && visible(summary), summaryNamed: !!summary && labelled(summary).named,
        summaryKeyboard: !!summary && summary.tabIndex === 0 && !summary.closest('[inert],[aria-hidden="true"]'),
        summaryHeight: summary ? rect(summary).height : 0,
        ownedNavigation: ownedNav ? { named: ['Machine navigation', 'Local navigation'].includes(ownedNav.getAttribute('aria-label')),
          availability: navigationAvailability(ownedNav, menu),
          links: [...ownedNav.querySelectorAll('a[href]')].map(link => navigationLink(link, menu)) } : null };
    });
    const durations = value => value.split(',').map(v => parseFloat(v) * (v.trim().endsWith('ms') ? 0.001 : 1));
    const motions = visibleElements.map(el => {
      const cs = getComputedStyle(el);
      return { selector: selector(el), transitionDurations: durations(cs.transitionDuration), animationDurations: cs.animationName === 'none' ? [0] : durations(cs.animationDuration), scrollBehavior: cs.scrollBehavior };
    });
    const active = document.activeElement;
    let focus = null;
    if (active && active !== document.body && active !== document.documentElement) {
      const cs = getComputedStyle(active);
      // Outlines paint against the surrounding surface, outside the active element's own fill.
      focus = { selector: selector(active), visible: visible(active), focusVisible: active.matches(':focus-visible'), outlineStyle: cs.outlineStyle, outlineWidth: parseFloat(cs.outlineWidth), outlineOffset: parseFloat(cs.outlineOffset), color: cs.outlineColor, layers: layers(active.parentElement || active).concat({ backgroundColor: 'rgba(0, 0, 0, 0)', backgroundImage: 'none', opacity: Number(cs.opacity) }) };
    }
    // M0-T6: rendered Ops-workspace semantics. These are structural facts (counts, keys, labels),
    // never payload text, URLs with queries or attribute values. The checker validates them when
    // present; a caller asking for opsParity requires them to be present.
    const versionText = el => [...el.childNodes].some(n => n.nodeType === 3 && /\bv?\d+\.\d+\.\d+/.test(n.textContent || ''));
    const versionNodes = [...document.querySelectorAll('body *')].filter(el =>
      !el.closest('style,script,[hidden],.xterm') && visible(el) && versionText(el));
    const opsSemantics = {
      pageTokens: document.querySelectorAll('[aria-current="page"]').length,
      routeNavCurrents: [...document.querySelectorAll('nav.local-nav')].filter(visible)
        .map(n => n.querySelectorAll('[aria-current="page"]').length),
      // The old view tabs are not routes; the phone app bar IS a rendered route nav and owns the
      // single page token at that breakpoint, so its current marker is reported separately.
      viewNavCurrents: document.querySelectorAll('.final-nav [aria-current="page"]').length,
      appBarCurrents: document.querySelectorAll('.local-tabbar [aria-current="page"]').length,
      versionSites: versionNodes.length,
      // R10-365: the version token appears exactly once, in the Overview version tile. The
      // Machine details section carries build/install/pack facts but no second copy of it.
      versionInOverviewTile: versionNodes.length === 1 && !!versionNodes[0]?.closest('#overview-version'),
      versionDuplicatedInMachine: versionNodes.some(el => !!el.closest('#machine-details')),
      emptyKeys: [...document.querySelectorAll('[data-empty-key]')].filter(visible).map(el => el.dataset.emptyKey),
      cardKinds: [...document.querySelectorAll('[data-ui-card]')].filter(visible).map(el => el.dataset.uiCard),
      artifacts: [...document.querySelectorAll('.ops-artifacts')].filter(visible).length,
      appBarLabels: [...document.querySelectorAll('.local-tabbar a')].filter(visible).map(a =>
        [...a.childNodes].filter(n => n.nodeType === 3 || (n.nodeType === 1 && n.getAttribute('aria-hidden') !== 'true'))
          .map(n => n.textContent).join('').trim()),
      statusStrip: [...document.querySelectorAll('.ops-status')].filter(visible).length,
      actionHeading: [...document.querySelectorAll('h2')].some(h => h.textContent.trim() === 'Needs your attention'),
      attentionActions: [...document.querySelectorAll('#overview-attention .final-attention-row a')]
        .filter(visible).map(a => a.textContent.trim()),
    };
    return {
      schemaVersion: 1,
      opsSemantics,
      viewport: { width: innerWidth, height: innerHeight, scale: visualViewport?.scale || 1 },
      document: { scrollWidth: document.documentElement.scrollWidth, clientWidth: width, bodyScrollWidth: document.body?.scrollWidth || 0 },
      media: { forcedColors: matchMedia('(forced-colors: active)').matches, reducedMotion: matchMedia('(prefers-reduced-motion: reduce)').matches },
      headings: visibleElements.filter(el => /^H[1-6]$/.test(el.tagName)).map(el => ({ selector: selector(el), level: Number(el.tagName.slice(1)) })),
      landmarks: visibleElements.filter(el => el.matches('main,[role="main"]')).map(el => ({ selector: selector(el), kind: 'main' })),
      nav, navigationMenus,
      skip: { exists: !!skipLink, first: keyboardCandidates[0] === skipLink, targetExists: !!skipTarget, targetMain: !!skipTarget?.matches('main,[role="main"]'), targetFocusable: !!skipTarget && (skipTarget.tabIndex >= 0 || skipTarget.hasAttribute('tabindex')) },
      controls, texts, panes, boxes, motions, focus,
    };
  } catch {
    return { schemaVersion: 1, captureError: 'dom-capture-failed' };
  }
}

/**
 * Browser-side live hit test for one control, used by the rendered gate on the unscrolled page.
 * Deliberately self-contained so `fn.toString()` can serialise it into CDP. It shares the rule
 * with captureA11yExtensionSnapshot's hit(): an off-screen centre is scrolled into view, measured
 * there, and every scroll offset is restored; a control that is already in view is never moved, so
 * a genuine overlay still fails. Only a structural selector, sizes and booleans leave the page.
 */
export function hitTestLiveControl(options = {}) {
  const nodes = [...document.querySelectorAll(options.selector)];
  if (nodes.length !== 1) return { count: nodes.length };
  const el = nodes[0], parts = [];
  for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
    const tag = node.localName;
    const siblings = node.parentElement ? [...node.parentElement.children].filter(s => s.localName === tag) : [node];
    parts.unshift(`${tag}:nth-of-type(${siblings.indexOf(node) + 1})`);
  }
  const offsets = [];
  for (let node = el; node; node = node.parentElement) offsets.push([node, node.scrollTop, node.scrollLeft]);
  const doc = document.scrollingElement;
  if (doc && !offsets.some(([node]) => node === doc)) offsets.push([doc, doc.scrollTop, doc.scrollLeft]);
  try {
    const before = el.getBoundingClientRect();
    const cx = before.left + before.width / 2, cy = before.top + before.height / 2;
    if (!(cx >= 0 && cx <= innerWidth && cy >= 0 && cy <= innerHeight)) {
      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      el.getBoundingClientRect(); // force the new offsets into layout before the hit test
    }
    const r = el.getBoundingClientRect();
    const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return {
      count: 1, selector: parts.join('>'), width: r.width, height: r.height, hitTested: true,
      hittable: !!top && (top === el || el.contains(top) || top.contains(el)),
    };
  } finally {
    for (const [node, top, left] of offsets) { node.scrollTop = top; node.scrollLeft = left; }
  }
}

/**
 * Extra a11y evidence the main snapshot does not carry: xterm theme tokens, disabled paint,
 * card radius and interactive hit boxes. Serialized by the driver like captureDeviceUiSnapshot:
 * every DOM helper stays inside this function, and no text, URL or attribute value is returned.
 * The driver captures it once per colour scheme (CDP `Emulation.setEmulatedMedia`) and passes the
 * `{ light, dark }` pair to the node-side extension checks.
 */
export function captureA11yExtensionSnapshot(options = {}) {
  try {
    const rootStyle = getComputedStyle(document.documentElement);
    // A scheme may scope its palette to body.local-workspace: prefer body tokens, fall back to
    // :root exactly as the panel's own xterm theme does.
    const bodyStyle = document.body ? getComputedStyle(document.body) : rootStyle;
    const token = name => bodyStyle.getPropertyValue(name).trim() || rootStyle.getPropertyValue(name).trim();
    const selector = el => {
      const parts = [];
      for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
        const tag = node.localName;
        const siblings = node.parentElement ? [...node.parentElement.children].filter(s => s.localName === tag) : [node];
        parts.unshift(`${tag}:nth-of-type(${siblings.indexOf(node) + 1})`);
      }
      return parts.join('>');
    };
    const size = el => { const r = el.getBoundingClientRect(); return { width: r.width, height: r.height }; };
    // A bounding box alone cannot see an overlay: ask the document what actually receives a click
    // at the centre. hitTested distinguishes "measured" from "occluded", and the containment test
    // accepts a child/text node that belongs to the control without echoing any of its content.
    // A painted control can sit past the fold of its own scroller: the mobile panel body is taller
    // than the window, so its centre is outside the viewport and elementFromPoint can only return
    // null there. That is a false occlusion, not an overlay. Bring such a control into view first,
    // hit-test the control at its scrolled centre, then put every scroll offset back. Controls whose
    // centre is already in the viewport are never moved, so a real overlay over them still fails.
    // `behavior:'instant'` makes the scroll and the layout it causes synchronous; this capture is
    // serialised into CDP and must return a plain object, so it cannot await a frame or a Promise.
    const hit = el => {
      const offsets = [];
      for (let node = el; node; node = node.parentElement) offsets.push([node, node.scrollTop, node.scrollLeft]);
      const doc = document.scrollingElement;
      if (doc && !offsets.some(([node]) => node === doc)) offsets.push([doc, doc.scrollTop, doc.scrollLeft]);
      const restore = () => {
        for (const [node, top, left] of offsets) { node.scrollTop = top; node.scrollLeft = left; }
      };
      try {
        const before = el.getBoundingClientRect();
        const cx = before.left + before.width / 2, cy = before.top + before.height / 2;
        if (!(cx >= 0 && cx <= innerWidth && cy >= 0 && cy <= innerHeight)) {
          el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
          el.getBoundingClientRect(); // force the new offsets into layout before the hit test
        }
        const r = el.getBoundingClientRect();
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        return { ...size(el), hitTested: true, hittable: !!top && (top === el || el.contains(top) || top.contains(el)) };
      } finally {
        restore();
      }
    };
    const visible = el => {
      const cs = getComputedStyle(el), r = size(el);
      return cs.display !== 'none' && cs.visibility !== 'hidden' && Number(cs.opacity) > 0
        && el.getClientRects().length > 0 && r.width > 0 && r.height > 0;
    };
    const layers = el => {
      const result = [];
      for (let node = el; node; node = node.parentElement) {
        const cs = getComputedStyle(node);
        result.unshift({ backgroundColor: cs.backgroundColor, backgroundImage: cs.backgroundImage === 'none' ? 'none' : 'present', opacity: Number(cs.opacity) });
      }
      return result;
    };
    // The same 16 roles panel-terminal.js hands xterm, read from the computed theme tokens.
    // The first token is authoritative; later ones are the older sheet's equivalent so a
    // palette without dedicated bright tokens is still measured, never silently skipped.
    const ansiTokens = {
      black: ['--ink'], red: ['--term-red'], green: ['--term-green'], yellow: ['--term-yellow'],
      blue: ['--term-blue'], magenta: ['--term-magenta'], cyan: ['--term-cyan'], white: ['--muted'],
      brightBlack: ['--term-bright-black', '--faint', '--ink'],
      brightRed: ['--term-bright-red', '--error', '--term-red'],
      brightGreen: ['--term-bright-green', '--ok', '--term-green'],
      brightYellow: ['--term-bright-yellow', '--warn', '--term-yellow'],
      brightBlue: ['--term-bright-blue', '--term-blue'],
      brightMagenta: ['--term-bright-magenta', '--term-magenta'],
      brightCyan: ['--term-bright-cyan', '--term-cyan'],
      brightWhite: ['--term-bright-white', '--ink'],
    };
    const ansi = {};
    for (const [role, properties] of Object.entries(ansiTokens)) {
      for (const property of properties) {
        const value = token(property);
        if (value) { ansi[role] = value; break; }
      }
    }
    const disabledText = [...new Set([...document.querySelectorAll(':disabled,[aria-disabled="true"]')])].filter(visible)
      .filter(el => [...el.childNodes].some(node => node.nodeType === 3 && node.textContent.trim()))
      .map(el => ({ selector: selector(el), color: getComputedStyle(el).color, layers: layers(el) }));
    // Keys come from the full matched list, so a scheme-dependent hidden sibling cannot renumber
    // a card into looking like a different element in the parity check. Keys are indices only:
    // no id, class or attribute value is ever copied into evidence.
    const cardSelector = '.card,.metric-card,.panel,.final-card,.final-stat,.final-detail,.final-settings,.final-session-rail';
    const cards = [...document.querySelectorAll(cardSelector)];
    const cardRadii = cards
      .map((el, index) => {
        const cs = getComputedStyle(el);
        return {
          key: `card:${index}`, selector: selector(el),
          radius: {
            topLeft: cs.borderTopLeftRadius, topRight: cs.borderTopRightRadius,
            bottomLeft: cs.borderBottomLeftRadius, bottomRight: cs.borderBottomRightRadius,
          },
        };
      })
      .filter((_, index) => visible(cards[index]));
    const hitAreas = [...document.querySelectorAll('button,a[href],input:not([type="hidden"]),select,textarea,summary,[role="button"],[role="link"]')]
      // The skip link is intentionally clipped to 1x1 until focused; it is measured by the
      // main gate's keyboard contract, not by painted pointer-target size.
      .filter(el => visible(el) && !el.matches('a.device-skip'))
      .map(el => ({ selector: selector(el), ...hit(el) }));
    return {
      schemaVersion: 1,
      scheme: matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light',
      terminal: { canvas: token('--term-bg') || token('--term-canvas') || token('--surface') || '#ffffff', ansi },
      disabledText, cardRadii, hitAreas,
    };
  } catch {
    return { schemaVersion: 1, captureError: 'a11y-extension-capture-failed' };
  }
}

function rgba(value) {
  if (typeof value !== 'string') return null;
  if (value === 'transparent') return [0, 0, 0, 0];
  // Captured theme tokens legitimately use CSS shorthand (#fff); a derived canvas must not be
  // rejected as unsupported paint just because it is shorter than six hex digits.
  const short = /^#([\da-f]{3}|[\da-f]{4})$/i.exec(value);
  if (short) value = '#' + [...short[1]].map(digit => digit + digit).join('');
  const hex = /^#([\da-f]{6}|[\da-f]{8})$/i.exec(value);
  if (hex) return [0, 2, 4].map(i => parseInt(hex[1].slice(i, i + 2), 16) / 255).concat(hex[1].length === 8 ? parseInt(hex[1].slice(6), 16) / 255 : 1);
  const match = /^(rgba?|color)\((.*)\)$/.exec(value.trim());
  if (!match) return null;
  const srgb = match[1] === 'color';
  let body = match[2].trim();
  if (srgb) { if (!body.startsWith('srgb ')) return null; body = body.slice(5); }
  const tokens = body.replace(/[,/]/g, ' ').split(/\s+/);
  if (tokens.length !== 3 && tokens.length !== 4) return null;
  const channels = tokens.map((token, index) => {
    if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)%?$/.test(token)) return NaN;
    const number = parseFloat(token);
    return token.endsWith('%') ? number / 100 : number / (index === 3 || srgb ? 1 : 255);
  });
  if (channels.length === 3) channels.push(1);
  return channels.every(c => Number.isFinite(c) && c >= 0 && c <= 1) ? channels : null;
}
function over(foreground, background) {
  const alpha = foreground[3] + background[3] * (1 - foreground[3]);
  if (!alpha) return [0, 0, 0, 0];
  return [0, 1, 2].map(i => (foreground[i] * foreground[3] + background[i] * background[3] * (1 - foreground[3])) / alpha).concat(alpha);
}
function pixel(layers, foreground = [0, 0, 0, 0]) {
  let result = foreground;
  for (const layer of [...layers].reverse()) {
    const background = rgba(layer.backgroundColor);
    if (!background || layer.backgroundImage !== 'none') return null;
    result = over(result, background);
    result[3] *= layer.opacity;
  }
  return over(result, [1, 1, 1, 1]);
}
function contrast(color, layers) {
  const foreground = rgba(color), background = pixel(layers);
  if (!foreground || !background) return null;
  const painted = pixel(layers, foreground);
  if (!painted) return null;
  const luminance = rgb => rgb.slice(0, 3).map(c => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4).reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
  const a = luminance(painted), b = luminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/** Node-side policy and math. Invalid/missing measurements fail closed; diagnostics never echo payloads. */
export function checkDeviceUiSnapshot(snapshot, options = {}) {
  const failures = [], metrics = {};
  const fail = (check, detail) => failures.push({ check, detail });
  const result = () => ({ failures, metrics });
  const object = v => v !== null && typeof v === 'object' && !Array.isArray(v);
  const finite = v => typeof v === 'number' && Number.isFinite(v);
  const positive = v => finite(v) && v > 0;
  const bool = v => typeof v === 'boolean';
  const str = v => typeof v === 'string';
  const array = (v, predicate) => Array.isArray(v) && v.every(x => object(x) && predicate(x));
  const availability = v => object(v) && ['displayed','visibility','unhidden','uninert','ariaExposed','painted','unclipped','contentVisible','noOtherClosedDisclosure'].every(k => bool(v[k]));
  const routeLink = l => str(l.path) && ['current','named','keyboard','visible'].every(k => bool(l[k]));
  const ownedNavigation = n => n === null || object(n) && bool(n.named) && availability(n.availability)
    && array(n.links, l => routeLink(l) && availability(l.availability));
  const diagnostic = v => typeof v === 'string' && /^[a-z][a-z0-9-]*:nth-of-type\([1-9]\d*\)(>[a-z][a-z0-9-]*:nth-of-type\([1-9]\d*\))*$/.test(v) ? v : 'element';
  const paint = v => Array.isArray(v) && v.length > 0 && v.every(l => object(l) && str(l.backgroundColor) && str(l.backgroundImage) && finite(l.opacity) && l.opacity >= 0 && l.opacity <= 1);
  if (!object(options) || (options.expectedH1Count !== undefined && (!Number.isInteger(options.expectedH1Count) || options.expectedH1Count < 0))
    || (options.viewportWidth !== undefined && !positive(options.viewportWidth)) || (options.zoom !== undefined && !positive(options.zoom))
    || ['forcedColors', 'reducedMotion', 'checkFocus', 'opsParity'].some(k => options[k] !== undefined && !bool(options[k]))
    || (options.caseName !== undefined && !str(options.caseName))
    || (options.minDisabledTextSamples !== undefined && !(Number.isInteger(options.minDisabledTextSamples) && options.minDisabledTextSamples >= 0))
    || (options.expectedRoute !== undefined && !['/panel', '/activity'].includes(options.expectedRoute))) {
    fail('options', 'Invalid audit options'); return result();
  }
  if (!object(snapshot) || snapshot.schemaVersion !== 1 || snapshot.captureError !== undefined
    || !object(snapshot.viewport) || !positive(snapshot.viewport.width) || !positive(snapshot.viewport.height) || !positive(snapshot.viewport.scale)
    || !object(snapshot.document) || !['scrollWidth', 'clientWidth', 'bodyScrollWidth'].every(k => finite(snapshot.document[k]) && snapshot.document[k] >= 0) || !positive(snapshot.document.clientWidth)
    || !object(snapshot.media) || !bool(snapshot.media.forcedColors) || !bool(snapshot.media.reducedMotion)
    || !array(snapshot.headings, h => str(h.selector) && Number.isInteger(h.level) && h.level >= 1 && h.level <= 6)
    || !array(snapshot.landmarks, l => str(l.selector) && l.kind === 'main')
    || !array(snapshot.nav, n => str(n.selector) && ['desktop','mobile'].includes(n.kind) && bool(n.named) && array(n.links, routeLink))
    || !array(snapshot.navigationMenus, m => str(m.selector) && ['open','ownsNav','summaryVisible','summaryNamed','summaryKeyboard'].every(k => bool(m[k])) && finite(m.summaryHeight) && m.summaryHeight >= 0 && ownedNavigation(m.ownedNavigation))
    || !object(snapshot.skip) || !['exists', 'first', 'targetExists', 'targetMain', 'targetFocusable'].every(k => bool(snapshot.skip[k]))
    || !array(snapshot.controls, c => str(c.selector) && str(c.kind) && finite(c.height) && c.height >= 0 && ['named', 'visibleLabel', 'keyboard', 'ariaHidden', 'disabled'].every(k => bool(c[k])) && (c.sizeRequired === undefined || bool(c.sizeRequired)))
    || !array(snapshot.texts, t => str(t.selector) && positive(t.fontSize) && ['key', 'meta'].includes(t.category) && str(t.color) && paint(t.layers)) || snapshot.texts.length === 0
    || !array(snapshot.panes, p => str(p.selector) && finite(p.clientWidth) && p.clientWidth >= 0 && finite(p.scrollWidth) && p.scrollWidth >= 0 && bool(p.intentional) && ['left', 'right', 'containerLeft', 'containerRight'].every(k => finite(p[k])))
    || !array(snapshot.boxes, b => str(b.selector) && ['left', 'right', 'top', 'bottom', 'limitLeft', 'limitRight', 'containerLeft', 'containerRight'].every(k => finite(b[k])) && ['limitTop', 'limitBottom'].every(k => b[k] === null || finite(b[k])) && bool(b.intentional))
    || !array(snapshot.motions, m => str(m.selector) && [m.transitionDurations, m.animationDurations].every(a => Array.isArray(a) && a.length > 0 && a.every(v => finite(v) && v >= 0)) && str(m.scrollBehavior))
    || !(snapshot.focus === null || (object(snapshot.focus) && str(snapshot.focus.selector) && bool(snapshot.focus.visible) && bool(snapshot.focus.focusVisible) && str(snapshot.focus.outlineStyle) && finite(snapshot.focus.outlineWidth) && finite(snapshot.focus.outlineOffset) && str(snapshot.focus.color) && paint(snapshot.focus.layers)))) {
    fail('snapshot', 'Missing, malformed, or unsupported DOM measurements'); return result();
  }
  const s = snapshot;
  // M0-T6 ops parity. A hand-built fixture without opsSemantics stays valid for the older checks;
  // a real `captureDeviceUiSnapshot` always supplies these facts, and opsParity makes them required.
  const ops = s.opsSemantics;
  const int = v => Number.isInteger(v) && v >= 0;
  const strings = v => Array.isArray(v) && v.every(str);
  const opsShape = ops && object(ops)
    && int(ops.pageTokens) && int(ops.viewNavCurrents) && int(ops.versionSites) && int(ops.artifacts)
    && (ops.appBarCurrents === undefined || int(ops.appBarCurrents))
    && Array.isArray(ops.routeNavCurrents) && ops.routeNavCurrents.every(int)
    && bool(ops.versionInOverviewTile) && bool(ops.versionDuplicatedInMachine)
    && strings(ops.emptyKeys) && strings(ops.cardKinds) && strings(ops.attentionActions)
    && strings(ops.appBarLabels) && int(ops.statusStrip) && bool(ops.actionHeading);
  if (options.opsParity && !opsShape) fail('ops-semantics-snapshot', 'Ops parity requires complete rendered semantics');
  // R10-365: the product /activity route is now a preset of this same panel renderer and gets the
  // new IA rules. The activity-contract FIXTURE documents (two-route legacy nav) still render the
  // legacy renderer, so their own version/nav semantics are checked by the navigation rule above,
  // not by the panel's version-tile rule. The landing page supplies no opsSemantics at all.
  const legacyActivityFixture = options.expectedRoute === '/activity'
    && (s.nav[0]?.links?.length === 2 || s.navigationMenus[0]?.ownedNavigation?.links?.length === 2);
  const opsApplies = !!opsShape && !legacyActivityFixture;
  if (opsApplies) {
    const emptyKeys = ['E1', 'E2', 'E3', 'E4', 'E5', 'E6', 'E7'];
    const cardKinds = ['agent_step', 'browser', 'screenshot', 'terminal', 'file_diff',
      'screen_op', 'file_op', 'release_ci', 'approval', 'decision'];
    metrics.ops = { pageTokens: ops.pageTokens, versionSites: ops.versionSites,
      emptyKeys: ops.emptyKeys.length, cardKinds: ops.cardKinds.length, artifacts: ops.artifacts };
    const appBarVisible = ops.appBarLabels.length > 0;
    const routeCurrents = ops.routeNavCurrents || [];
    if (ops.pageTokens !== 1 || (!appBarVisible && routeCurrents.some(n => n !== 1))
      || (appBarVisible && routeCurrents.some(n => n > 1))) {
      fail('ops-current-route', 'Exactly one current-page marker per document, at most one per rendered nav');
    }
    if (ops.viewNavCurrents !== 0) fail('ops-view-current', 'View and session selection are data attributes, not a second aria-current="page"');
    // The phone bar is a real route nav. Its visible destination — or an opened disclosure — owns
    // the one page token at that breakpoint; a CLOSED disclosure never does. Fixtures without a
    // rendered bar (desktop, legacy two-route documents) must report no bar token at all.
    if (appBarVisible) {
      const visibleCurrents = ops.appBarCurrents + routeCurrents.reduce((sum, n) => sum + n, 0);
      if (visibleCurrents !== 1) fail('ops-app-bar-current', 'Exactly one visible current-page marker at phone widths');
    } else if (ops.appBarCurrents !== undefined && ops.appBarCurrents !== 0) {
      fail('ops-app-bar-current', 'A hidden app bar may not carry a current-page marker');
    }
    // A Terminal/Machine view hides the Overview pane, so the version token is legitimately absent
    // there; it is never more than one site, never outside the tile and never in Machine details.
    if (ops.versionSites > 1 || (ops.versionSites === 1 && !ops.versionInOverviewTile) || ops.versionDuplicatedInMachine) fail('ops-version-once', 'Version appears at most once, in the Overview tile, and never in Machine details');
    if (ops.emptyKeys.some(k => !emptyKeys.includes(k))) fail('ops-empty-key', `Empty key outside closed E1–E7 set`);
    if (ops.cardKinds.some(k => !cardKinds.includes(k))) fail('ops-typed-card', 'Card kind outside the closed ten-value ui_card set');
    if (ops.appBarLabels.length && ops.appBarLabels.join('|') !== 'Overview|Activity|Terminal|Machine') fail('ops-app-bar', 'Phone app bar must be Overview/Activity/Terminal/Machine in that order');
    if (options.opsParity && (ops.statusStrip !== 1 || !ops.actionHeading || ops.attentionActions.length === 0 || ops.attentionActions.length > 2)) fail('ops-status-strip', 'One status strip, a Needs your attention heading and at most two real action rows are required');
  }
  metrics.viewportWidth = s.viewport.width;
  metrics.h1Count = s.headings.filter(h => h.level === 1).length;
  metrics.mainCount = s.landmarks.length;
  metrics.controlCount = s.controls.length;
  metrics.textCount = s.texts.length;
  const contained = p => p.containerLeft >= -1 && p.containerRight <= s.document.clientWidth + 1;
  const boundedPane = p => contained(p) && p.left >= -1 && p.right <= s.document.clientWidth + 1;
  metrics.intentionalScrollCount = s.panes.filter(p => p.intentional && boundedPane(p) && p.scrollWidth > p.clientWidth + 1).length;
  metrics.forcedColors = s.media.forcedColors;
  metrics.reducedMotion = s.media.reducedMotion;
  metrics.scale = s.viewport.scale;
  if (options.viewportWidth !== undefined && Math.abs(s.viewport.width - options.viewportWidth) > 1) fail('viewport', 'CSS viewport width differs from requested width');
  if (options.zoom !== undefined && Math.abs(s.viewport.scale - options.zoom) > 0.01) fail('zoom', 'Visual viewport scale differs from requested scale');
  if (options.forcedColors !== undefined && s.media.forcedColors !== options.forcedColors) fail('forced-colors', 'Forced-colors emulation does not match request');
  if (options.reducedMotion !== undefined && s.media.reducedMotion !== options.reducedMotion) fail('reduced-motion', 'Reduced-motion emulation does not match request');
  if (options.expectedH1Count === undefined ? metrics.h1Count > 1 : metrics.h1Count !== options.expectedH1Count) fail('headings', `Visible h1 count ${metrics.h1Count} violates page expectation`);
  if (s.landmarks.length !== 1) fail('main-landmark', `Expected one visible main landmark; measured ${s.landmarks.length}`);
  if (!Object.values(s.skip).every(Boolean)) fail('skip-link', 'Skip link must precede controls and resolve to a focusable main landmark');
  // R10-365: the product panel has ONE rail with four destinations —
  // Overview(/panel), Activity(/activity), Terminal, Machine — and exactly one current-page
  // marker. Legacy activity-contract fixtures still render their own two-route document; keep
  // that contract strict too instead of weakening either surface.
  const panelRoutes = links => links.length === 4
    && links.map(l => l.label).join('|') === 'Overview|Activity|Terminal|Machine'
    && links.filter(l => l.path === '/panel').length === 3
    && links.filter(l => l.path === '/activity').length === 1;
  const legacyRoutes = links => links.length === 2
    && ['/panel', '/activity'].every(path => links.filter(l => l.path === path).length === 1);
  const routeShapeValid = links => (panelRoutes(links) || legacyRoutes(links))
    && links.every(l => l.named && l.keyboard);
  const routesValid = links => routeShapeValid(links) && links.filter(l => l.current).length === 1
    && (options.expectedRoute === undefined || links.some(l => l.path === options.expectedRoute && l.current));
  // At phone widths the rendered app bar owns the single page token. Its disclosure — open or
  // closed — still has to name both real routes (including the expected one) but may not claim a
  // second current marker. Documents without a rendered bar keep the original one-current rule.
  const appBarOwnsCurrent = !!opsShape && !!ops && ops.appBarLabels.length > 0;
  const menuRoutesValid = (links, open) => appBarOwnsCurrent
    ? routeShapeValid(links)
      && (open ? links.filter(l => l.current).length <= 1 : links.every(l => !l.current))
      && (options.expectedRoute === undefined || links.some(l => l.path === options.expectedRoute))
    : routesValid(links);
  const independentlyAvailable = v => Object.values(v).every(Boolean);
  // The approved phone layout hides a CLOSED native menu's owned nav with `display:none` so its
  // two route links cannot be phantom hit targets under the sticky header (panel.rs
  // FINAL_PHONE_APP_BAR / 60866498, rendered-gate baseline 70b69da9). That makes the single
  // `displayed` availability fact false BY DESIGN while closed; every other fact, the owned
  // structure, the two distinct routes and the current route are still enforced. An OPEN menu
  // keeps the full contract, and the keyboard-open interaction re-checks the links once visible.
  const availableWhileClosed = v => Object.entries(v).every(([key, value]) => key === 'displayed' || value === true);
  const availabilityFor = (m, v) => (m.open ? independentlyAvailable : availableWhileClosed)(v);
  const menusValid = s.navigationMenus.length <= 1 && s.navigationMenus.every(m =>
    m.ownsNav && m.summaryVisible && m.summaryNamed && m.summaryKeyboard && m.summaryHeight >= 32
    && m.ownedNavigation && m.ownedNavigation.named && availabilityFor(m, m.ownedNavigation.availability)
    && menuRoutesValid(m.ownedNavigation.links, m.open)
    && m.ownedNavigation.links.every(l => availabilityFor(m, l.availability) && l.visible === m.open));
  const renderedRoutesValid = nav => appBarOwnsCurrent && nav.kind === 'mobile'
    ? menuRoutesValid(nav.links, true)
    : routesValid(nav.links);
  const visibleNavigation = s.nav.length === 1 && s.nav[0].named
    && s.nav[0].kind === (s.navigationMenus.length ? 'mobile' : 'desktop')
    && renderedRoutesValid(s.nav[0]) && s.nav[0].links.every(l => l.visible);
  const closedNativeMenu = s.nav.length === 0 && s.navigationMenus.length === 1 && !s.navigationMenus[0].open;
  const consistentMenu = s.navigationMenus.length === 0 || s.navigationMenus[0].open === (s.nav.length > 0);
  metrics.navigationMode = visibleNavigation ? 'visible' : closedNativeMenu && menusValid ? 'closed-native-menu' : 'unavailable';
  if (!menusValid || !consistentMenu || !(visibleNavigation || closedNativeMenu)) fail('navigation', 'Device navigation must expose both routes with the correct current page, or a named keyboard-operable native menu awaiting open-link verification');
  if (s.document.scrollWidth > s.document.clientWidth + 1 || s.document.bodyScrollWidth > s.document.clientWidth + 1) fail('document-overflow', `Document width ${Math.max(s.document.scrollWidth, s.document.bodyScrollWidth)} exceeds viewport ${s.document.clientWidth}`);
  for (const p of s.panes) if (p.scrollWidth > p.clientWidth + 1 && !(p.intentional && boundedPane(p))) fail('pane-overflow', `${diagnostic(p.selector)} has ${Math.round(p.scrollWidth - p.clientWidth)}px horizontal overflow`);
  for (const b of s.boxes) if (!(b.intentional && contained(b)) && (b.left < b.limitLeft - 1 || b.right > b.limitRight + 1 || (b.limitTop !== null && b.top < b.limitTop - 1) || (b.limitBottom !== null && b.bottom > b.limitBottom + 1))) fail('clipping', `${diagnostic(b.selector)} extends outside its reachable bounds`);
  for (const c of s.controls) {
    const name = diagnostic(c.selector);
    if (!c.named) fail('control-name', `${name} has no accessible-name source`);
    if (['input', 'select', 'textarea'].includes(c.kind) && !c.visibleLabel) fail('input-label', `${name} has no visible associated label`);
    if (c.sizeRequired !== false && c.height < 32) fail('control-size', `${name} click target is ${c.height.toFixed(2)}px high; expected at least 32px`);
    if (!c.disabled && !c.keyboard) fail('keyboard', `${name} is excluded from natural keyboard order or uses positive tabindex`);
    if (!c.disabled && c.ariaHidden) fail('hidden-focus', `${name} is interactive inside aria-hidden content`);
  }
  const ratios = [];
  for (const t of s.texts) {
    if (t.fontSize < (t.category === 'meta' ? 12 : 13)) fail(`${t.category}-text-size`, `${diagnostic(t.selector)} is ${t.fontSize}px; expected at least ${t.category === 'meta' ? 12 : 13}px`);
    const ratio = contrast(t.color, t.layers);
    if (ratio === null) fail('text-contrast-unmeasured', `${diagnostic(t.selector)} has unsupported paint; contrast requires visual review`);
    else { ratios.push(ratio); if (ratio < 4.5) fail('text-contrast', `${diagnostic(t.selector)} contrast ${ratio.toFixed(3)} is below 4.5`); }
  }
  metrics.minTextContrast = ratios.length ? Math.min(...ratios) : null;
  metrics.measuredTextContrastCount = ratios.length;
  if (options.checkFocus) {
    const f = s.focus;
    if (!f || !f.visible || !f.focusVisible || f.outlineStyle !== 'solid' || f.outlineWidth < 2 || f.outlineOffset < 2) fail('focus', 'Keyboard focus must be visible with a solid outline at least 2px wide and 2px offset');
    if (f) {
      const ratio = contrast(f.color, f.layers);
      metrics.focusContrast = ratio;
      if (ratio === null) fail('focus-contrast-unmeasured', `${diagnostic(f.selector)} focus paint needs visual review`);
      else if (ratio < 3) fail('focus-contrast', `${diagnostic(f.selector)} focus contrast ${ratio.toFixed(3)} is below 3`);
    }
  }
  if (s.media.reducedMotion) for (const m of s.motions) if (m.transitionDurations.some(v => v > 0) || m.animationDurations.some(v => v > 0) || m.scrollBehavior === 'smooth') fail('motion', `${diagnostic(m.selector)} retains motion under reduced-motion`);
  if (s.a11yExtension !== undefined) {
    // Score ANSI against the canvas the page actually painted in each scheme, not the fixed
    // defaults. Only derived, allow-listed keys reach checkA11yExtension: raw snapshot options
    // carry base-gate keys that its stricter option validation must not see. A missing canvas
    // simply omits the override, so the extension's fail-closed evidence check still applies.
    const pair = s.a11yExtension;
    const extensionOptions = {};
    if (object(pair)) {
      if (object(pair.light) && object(pair.light.terminal) && str(pair.light.terminal.canvas)) extensionOptions.lightBackground = pair.light.terminal.canvas;
      if (object(pair.dark) && object(pair.dark.terminal) && str(pair.dark.terminal.canvas)) extensionOptions.darkBackground = pair.dark.terminal.canvas;
    }
    if (a11yNumber(options.minDisabledTextSamples)) extensionOptions.minDisabledTextSamples = options.minDisabledTextSamples;
    const extension = checkA11yExtension(pair, extensionOptions);
    failures.push(...extension.failures);
    metrics.a11yExtension = extension.metrics;
  }
  return result();
}

// ---- Reusable a11y gate extension -------------------------------------------------------
// A pair of captureA11yExtensionSnapshot() results, keyed by colour scheme. Every check fails
// closed on missing or malformed facts; diagnostics are selectors or fixed words, never input text.
const ANSI_ROLES = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white',
  'brightBlack', 'brightRed', 'brightGreen', 'brightYellow', 'brightBlue', 'brightMagenta', 'brightCyan', 'brightWhite'];
const A11Y_DEFAULTS = Object.freeze({ minContrast: 4.5, minHit: 32, minDisabledTextSamples: 0, lightBackground: '#ffffff', darkBackground: '#1e1f22' });
const CARD_CORNERS = ['topLeft', 'topRight', 'bottomLeft', 'bottomRight'];
const a11yObject = v => v !== null && typeof v === 'object' && !Array.isArray(v);
const a11yString = v => typeof v === 'string';
const a11yBool = v => typeof v === 'boolean';
const a11yNumber = v => typeof v === 'number' && Number.isFinite(v);
const a11yList = (v, predicate) => Array.isArray(v) && v.every(item => a11yObject(item) && predicate(item));
const a11yDiagnostic = v => a11yString(v) && /^[a-z][a-z0-9-]*:nth-of-type\([1-9]\d*\)(>[a-z][a-z0-9-]*:nth-of-type\([1-9]\d*\))*$/.test(v) ? v : 'element';
const backgroundLayers = color => [{ backgroundColor: color, backgroundImage: 'none', opacity: 1 }];
const a11yPaint = v => Array.isArray(v) && v.length > 0 && v.every(layer => a11yObject(layer)
  && a11yString(layer.backgroundColor) && a11yString(layer.backgroundImage) && a11yNumber(layer.opacity)
  && layer.opacity >= 0 && layer.opacity <= 1);

function a11yEvidence(pair) {
  if (!a11yObject(pair) || !a11yObject(pair.light) || !a11yObject(pair.dark)) return null;
  for (const scheme of ['light', 'dark']) {
    const s = pair[scheme];
    if (s.captureError !== undefined || s.schemaVersion !== 1 || s.scheme !== scheme
      || !a11yObject(s.terminal) || !a11yString(s.terminal.canvas) || !a11yObject(s.terminal.ansi)
      || !a11yList(s.disabledText, e => a11yString(e.selector) && a11yString(e.color) && a11yPaint(e.layers))
      || !a11yList(s.cardRadii, e => a11yString(e.key) && a11yString(e.selector) && a11yObject(e.radius)
        && CARD_CORNERS.every(corner => a11yString(e.radius[corner])))
      || !a11yList(s.hitAreas, e => a11yString(e.selector) && a11yNumber(e.width) && a11yNumber(e.height)
        && e.width >= 0 && e.height >= 0 && a11yBool(e.hitTested) && a11yBool(e.hittable))) return null;
  }
  return pair;
}
function a11yOptions(options) {
  if (!a11yObject(options)) return null;
  const settings = { ...A11Y_DEFAULTS, ...options };
  if (Object.keys(options).some(key => !(key in A11Y_DEFAULTS))) return null;
  if (!(a11yNumber(settings.minContrast) && settings.minContrast >= 1 && settings.minContrast <= 21)
    || !(a11yNumber(settings.minHit) && settings.minHit > 0)
    || !(Number.isInteger(settings.minDisabledTextSamples) && settings.minDisabledTextSamples >= 0)
    || !a11yString(settings.lightBackground) || !rgba(settings.lightBackground)
    || !a11yString(settings.darkBackground) || !rgba(settings.darkBackground)) return null;
  return settings;
}
function a11yGate(pair, options) {
  const failures = [], metrics = {};
  const fail = (check, detail) => failures.push({ check, detail });
  const settings = a11yOptions(options);
  if (!settings) fail('options', 'Invalid a11y extension options');
  else if (!a11yEvidence(pair)) fail('a11y-extension-snapshot', 'Missing or malformed light/dark a11y evidence');
  else return { failures, metrics, settings, evidence: pair, fail };
  return { failures, metrics, settings: null, evidence: null, fail };
}

/** Every captured xterm ANSI role must reach minContrast on its scheme's terminal background. */
export function checkTerminalAnsiContrast(pair, options = {}) {
  const gate = a11yGate(pair, options);
  if (!gate.evidence) return { failures: gate.failures, metrics: gate.metrics };
  const ratios = [];
  for (const scheme of ['light', 'dark']) {
    const layers = backgroundLayers(scheme === 'light' ? gate.settings.lightBackground : gate.settings.darkBackground);
    const schemeRatios = [];
    for (const role of ANSI_ROLES) {
      const color = gate.evidence[scheme].terminal.ansi[role];
      const ratio = a11yString(color) ? contrast(color, layers) : null;
      if (ratio === null) { gate.fail('terminal-ansi-paint', `${scheme} ${role} has unsupported ANSI paint`); continue; }
      schemeRatios.push(ratio);
      if (ratio < gate.settings.minContrast) gate.fail('terminal-ansi-contrast', `${scheme} ${role} contrast ${ratio.toFixed(3)} is below ${gate.settings.minContrast}`);
    }
    gate.metrics[scheme === 'light' ? 'minAnsiContrastLight' : 'minAnsiContrastDark'] = schemeRatios.length ? Math.min(...schemeRatios) : null;
    ratios.push(...schemeRatios);
  }
  gate.metrics.minAnsiContrast = ratios.length ? Math.min(...ratios) : null;
  return { failures: gate.failures, metrics: gate.metrics };
}

/** Visible disabled text must reach minContrast without relying on inherited opacity assumptions. */
export function checkDisabledTextContrast(pair, options = {}) {
  const gate = a11yGate(pair, options);
  if (!gate.evidence) return { failures: gate.failures, metrics: gate.metrics };
  const ratios = [];
  for (const scheme of ['light', 'dark']) {
    // Zero samples stay vacuous only while minDisabledTextSamples is zero. A caller that asks
    // for a real sample fails closed when the page yields fewer, so the check cannot pass on an
    // empty evidence list; any sample that is present must still meet the threshold.
    const samples = gate.evidence[scheme].disabledText;
    if (samples.length < gate.settings.minDisabledTextSamples) {
      gate.fail('disabled-text-evidence', `${scheme} has ${samples.length} disabled text samples; expected at least ${gate.settings.minDisabledTextSamples}`);
    }
    for (const sample of samples) {
      const ratio = contrast(sample.color, sample.layers);
      if (ratio === null) gate.fail('disabled-text-contrast-unmeasured', `${scheme} ${a11yDiagnostic(sample.selector)} disabled paint needs visual review`);
      else {
        ratios.push(ratio);
        if (ratio < gate.settings.minContrast) gate.fail('disabled-text-contrast', `${scheme} ${a11yDiagnostic(sample.selector)} disabled contrast ${ratio.toFixed(3)} is below ${gate.settings.minContrast}`);
      }
    }
  }
  gate.metrics.minDisabledTextContrast = ratios.length ? Math.min(...ratios) : null;
  return { failures: gate.failures, metrics: gate.metrics };
}

/** The same cards must carry the same corner radius in both colour schemes. */
export function checkCardRadiusParity(pair, options = {}) {
  const gate = a11yGate(pair, options);
  if (!gate.evidence) return { failures: gate.failures, metrics: gate.metrics };
  for (const scheme of ['light', 'dark']) if (!gate.evidence[scheme].cardRadii.length) gate.fail('card-radius-evidence', `${scheme} has no measurable card radius`);
  // Keys are generated indices from the full card list; selectors are only diagnostics, because
  // a scheme-dependent hidden sibling can renumber nth-of-type without changing the element.
  const byKey = scheme => new Map(gate.evidence[scheme].cardRadii.map(card => [card.key, card]));
  const light = byKey('light'), dark = byKey('dark');
  for (const [key, card] of light) {
    const other = dark.get(key);
    if (!other) gate.fail('card-radius-parity', `${a11yDiagnostic(card.selector)} has no dark-scheme radius`);
    else for (const corner of CARD_CORNERS) if (card.radius[corner] !== other.radius[corner]) {
      gate.fail('card-radius-parity', `${a11yDiagnostic(card.selector)} ${corner} radius ${card.radius[corner]} differs across colour schemes`);
    }
  }
  for (const [key, card] of dark) if (!light.has(key)) gate.fail('card-radius-parity', `${a11yDiagnostic(card.selector)} has no light-scheme radius`);
  gate.metrics.cardRadiusCount = Math.max(light.size, dark.size);
  return { failures: gate.failures, metrics: gate.metrics };
}

/** Every visible control, link, summary or ARIA button needs a minHit x minHit hit area. */
export function checkHitAreas(pair, options = {}) {
  const gate = a11yGate(pair, options);
  if (!gate.evidence) return { failures: gate.failures, metrics: gate.metrics };
  const dimensions = [];
  for (const scheme of ['light', 'dark']) {
    const areas = gate.evidence[scheme].hitAreas;
    if (!areas.length) gate.fail('hit-area-evidence', `${scheme} has no measurable interactive hit area`);
    for (const area of areas) {
      dimensions.push(area.width, area.height);
      if (area.width < gate.settings.minHit || area.height < gate.settings.minHit) {
        gate.fail('hit-area', `${scheme} ${a11yDiagnostic(area.selector)} hit area ${area.width.toFixed(1)}x${area.height.toFixed(1)} is below ${gate.settings.minHit}px`);
      }
      if (area.hitTested && !area.hittable) {
        gate.fail('hit-area-occluded', `${scheme} ${a11yDiagnostic(area.selector)} is not the hit target at its centre`);
      }
    }
  }
  gate.metrics.minHitDimension = dimensions.length ? Math.min(...dimensions) : null;
  return { failures: gate.failures, metrics: gate.metrics };
}

/** Reusable aggregate: the four checks over one light/dark capture pair. */
export function checkA11yExtension(pair, options = {}) {
  const failures = [], metrics = {};
  for (const check of [checkTerminalAnsiContrast, checkDisabledTextContrast, checkCardRadiusParity, checkHitAreas]) {
    const result = check(pair, options);
    failures.push(...result.failures);
    Object.assign(metrics, result.metrics);
  }
  return { failures, metrics };
}
