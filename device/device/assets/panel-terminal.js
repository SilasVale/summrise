// The panel's terminal: the browser half of the panel's own create/write/read/close. Everything
// else on the page is server-rendered, so this file only moves bytes between xterm and
// /api/terminal/*; the token in the page's meta tag is what proves the requests came from it.
(function () {
  // Read the device-local sheet; ANSI color roles stay on the shared product tokens. The S5
  // light/dark tokens are scoped to body.local-workspace: reading only :root saw the older dark
  // palette and painted it on the forced-white canvas (green 1.54:1). Body tokens win; the root
  // and the hard-coded fallbacks are both AA on that white canvas (>=4.5:1).
  function panelTerminalTheme() {
    const rootCss = getComputedStyle(document.documentElement);
    const css = document.body ? getComputedStyle(document.body) : rootCss;
    const token = (name, fallback) => (
      css.getPropertyValue(name).trim() || rootCss.getPropertyValue(name).trim() || fallback
    );
    const ink = token("--ink", "#22312c");
    const canvas = token("--term-canvas", token("--surface", "#ffffff"));
    return {
      background: canvas,
      foreground: ink,
      cursor: token("--accent", "#335f51"),
      cursorAccent: canvas,
      selectionBackground: token("--term-selection", "rgba(51,95,81,.18)"),
      black: ink,
      red: token("--term-red", "#c0392b"),
      green: token("--term-green", "#1a7f37"),
      yellow: token("--term-yellow", "#8a5a00"),
      blue: token("--term-blue", "#0b62c4"),
      magenta: token("--term-magenta", "#8331a0"),
      cyan: token("--term-cyan", "#0e7490"),
      white: token("--muted", "#6e6e73"),
      brightBlack: token("--term-bright-black", "#737378"),
      brightRed: token("--term-bright-red", "#a52a22"),
      brightGreen: token("--term-bright-green", "#146c34"),
      brightYellow: token("--term-bright-yellow", "#7a4b00"),
      brightBlue: token("--term-bright-blue", "#1d4ed8"),
      brightMagenta: token("--term-bright-magenta", "#7e22ce"),
      brightCyan: token("--term-bright-cyan", "#0e7490"),
      brightWhite: token("--term-bright-white", "#1d1d1f")
    };
  }

  const term = new Terminal({
    cursorBlink: true,
    fontSize: 13,
    fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--font-mono").trim() || "monospace",
    scrollback: 5000,
    theme: panelTerminalTheme(),
  });
  // A scheme change after load re-reads the same tokens; no palette is baked into the terminal.
  // xterm 5 removed setOption: live options are written through the options object.
  window.matchMedia?.("(prefers-color-scheme: dark)")?.addEventListener?.("change", () => {
    term.options.theme = panelTerminalTheme();
  });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  // Close is only a real action while a session exists. SSR disables it on first paint; the terminal
  // enables it as soon as a session attaches and disables it again when that session is released.
  const termClose = document.getElementById("term-close");
  // A lost connection stops the poll loop instead of retrying forever behind a "live" label;
  // Reconnect is the explicit way back in, so the user is never told a dead pane is live.
  const termReconnect = document.getElementById("term-reconnect");

  let session = null;
  let cursor = 0;
  let opened = false;
  let pending = "";
  let timer = null;
  let closed = false;
  let viewGeneration = 0;
  // One read loop per attach: a reconnect bumps this so the old loop stops even mid-request.
  let loopGeneration = 0;
  let wanted = null;
  let runner = null;
  // Failed polls retry with backoff up to this bound, then the pane says it is disconnected
  // and waits for Reconnect. A silent 300 ms retry forever used to keep "live" on a dead pane.
  const POLL_RETRY_LIMIT = 3;
  // Single-flight creation and cleanup-before-create keep this ledger bounded to one owned id.
  const cleanup = new Map();

  function status(text) {
    document.getElementById("term-status").textContent = text;
  }

  function showReconnect(show) {
    if (termReconnect) termReconnect.hidden = !show;
  }

  function terminalVisible() {
    const pane = document.getElementById("terminal-pane");
    if (!pane || pane.hidden) return false;
    return typeof pane.getClientRects !== "function" || pane.getClientRects().length > 0;
  }

  function presentTerminal() {
    if (!opened || !terminalVisible()) return;
    fit.fit();
    term.focus();
  }

  function token() {
    return document.querySelector('meta[name="summrise-panel"]').content;
  }

  async function call(path, options, requireOk = false) {
    const response = await fetch(path, {
      ...options,
      headers: { "x-summrise-panel": token(), ...(options && options.headers) },
    });
    let answer;
    try {
      answer = await response.json();
    } catch {
      // A rotated token answers an HTML 403: without this, JSON.parse's message was the only
      // clue and callers turned it into a generic "no answer".
      throw new Error(`HTTP ${response.status}`);
    }
    if (requireOk && !response.ok) {
      throw new Error(typeof answer?.error === "string" ? answer.error : `HTTP ${response.status}`);
    }
    return answer;
  }

  function flush() {
    timer = null;
    if (!session || pending === "" || closed) return;
    const data = pending;
    pending = "";
    call(`/api/terminal/${session}/write`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ data }),
    }, true).catch((error) => {
      // Typed bytes used to vanish without a message. Say they were not delivered, keep the
      // session (the read loop reports its own state) and offer the explicit way back.
      const reason = error && error.message ? error.message : "write failed";
      status(`keystroke not delivered: ${reason} · Reconnect to resume`);
      showReconnect(true);
    });
  }

  function clearInput() {
    if (timer) clearTimeout(timer);
    timer = null;
    pending = "";
  }

  function queue(chunk) {
    if (!session || closed) return;
    pending += chunk;
    if (pending.length >= 4096) {
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      flush();
      return;
    }
    if (!timer) timer = setTimeout(flush, 40);
  }

  function open() {
    // The SSR-disabled Close is enabled for every attach, not only the first xterm mount.
    // `retireSession()` disables it on New/Close, and a later attach used to early-return here
    // with Close still disabled — leaving a live session with no way to close it.
    if (termClose) termClose.disabled = !session;
    if (opened) return;
    opened = true;
    term.open(document.getElementById("term-host"));
    presentTerminal();
    term.onData(queue);
    term.onResize((size) => {
      if (!session || closed) return;
      call(`/api/terminal/${session}/resize`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ rows: size.rows, cols: size.cols }),
      }).catch(() => {});
    });
  }

  function create(kind) {
    // Capture the fields with the user's intent, even when another create is still pending.
    const body = { kind, rows: 30, cols: 100 };
    if (kind === "serial") {
      body.port = document.getElementById("term-port").value;
      body.baud = Number(document.getElementById("term-baud").value) || 115200;
    }
    return requestAction(body);
  }

  function requestAction(body) {
    wanted = { generation: ++viewGeneration, body };
    retireSession();
    status(cleanup.size || !body ? "closing session" : "opening session");
    return startActions();
  }

  function startActions() {
    if (!runner) {
      runner = runActions().finally(() => {
        runner = null;
        if (wanted) startActions();
      });
    }
    return runner;
  }

  async function releaseCleanup() {
    for (const [id, entry] of cleanup) {
      entry.inflight ||= call(`/api/terminal/${id}/close`, { method: "POST" }).catch(() => null);
      const answer = await entry.inflight;
      entry.inflight = null;
      if (answer?.closed !== true && answer?.error !== "unknown_session") return false;
      cleanup.delete(id);
    }
    return true;
  }

  function releaseFailed() {
    // Discard coalesced intent: a failed release retries only after another explicit action.
    wanted = null;
    status("Close failed. Use Close or New to retry releasing the session.");
  }

  async function runActions() {
    while (wanted) {
      const intent = wanted;
      wanted = null;
      if (cleanup.size && !await releaseCleanup()) {
        releaseFailed();
        return;
      }
      if (intent.generation !== viewGeneration) continue;
      if (!intent.body) {
        status("session closed");
        continue;
      }
      const answer = await call("/api/terminal/create", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(intent.body),
      }).catch(() => null);
      if (intent.generation !== viewGeneration) {
        if (answer?.id) {
          cleanup.set(answer.id, { inflight: null });
          if (!await releaseCleanup()) {
            releaseFailed();
            return;
          }
        }
        continue;
      }
      if (!answer?.id) {
        status(answer ? JSON.stringify(answer) : "Could not open the session. Use New to retry.");
        continue;
      }
      session = answer.id;
      cursor = 0;
      closed = false;
      term.reset();
      open();
      presentTerminal();
      showReconnect(false);
      status(`${answer.kind} ${answer.id} · live`);
      void loop();
    }
  }

  async function loop() {
    const id = session;
    const generation = ++loopGeneration;
    let failures = 0;
    while (session === id && !closed && generation === loopGeneration) {
      let answer = null;
      let reason = "";
      try {
        answer = await call(
          `/api/terminal/${id}/read?cursor=${cursor}&wait_ms=15000`,
          {},
          true,
        );
      } catch (error) {
        reason = error && error.message ? error.message : "connection failed";
      }
      // Close or New pty can replace the session while this read is in flight.
      // Its bytes, cursor and end fact belong only to the session that requested them.
      if (session !== id || closed || generation !== loopGeneration) return;
      if (!answer || answer.text === undefined) {
        failures += 1;
        if (!reason) {
          reason = answer && typeof answer.error === "string" ? answer.error : "no answer from the device";
        }
        if (failures >= POLL_RETRY_LIMIT) {
          status(`disconnected: ${reason} · Reconnect to resume`);
          showReconnect(true);
          return;
        }
        status(`connection interrupted: ${reason} · retrying (${failures}/${POLL_RETRY_LIMIT})`);
        await new Promise((resolve) => setTimeout(resolve, 300 * failures));
        continue;
      }
      failures = 0;
      showReconnect(false);
      // `text` is the lossy reading; `data_base64` is the bytes, which is what keeps a multi-byte
      // character intact when a poll boundary falls inside it.
      if (answer.data_base64) {
        term.write(Uint8Array.from(atob(answer.data_base64), (c) => c.charCodeAt(0)));
      } else if (answer.text) {
        term.write(answer.text);
      }
      if (typeof answer.cursor === "number") cursor = answer.cursor;
      // A session that ended is a fact, not a failed poll: say so and stop the loop. Without this,
      // the pane kept polling a dead id and looked like a live terminal with no output.
      if (answer.alive === false) {
        const code = typeof answer.exit_code === "number" ? ` (exit ${answer.exit_code})` : "";
        status(`session ended${code}`);
        clearInput();
        showReconnect(false);
        closed = true;
        // Retain the ended id so Close or New can release its registry row.
        return;
      }
      // The read long-polls for up to 15 s, so this pause is only the fallback for an older device
      // that answers immediately: it keeps that case from becoming a busy loop without adding a
      // visible delay to the live case, which returns as soon as bytes arrive.
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }

  function close() {
    return requestAction(null);
  }

  // The explicit way back after a lost connection: resume the same session from the cursor the
  // pane already has, or re-list and attach when there is no session left to resume.
  function reconnect() {
    showReconnect(false);
    if (!session || closed) {
      status("reconnecting · refreshing live terminals");
      void attachExisting();
      return;
    }
    status(`reconnecting to ${session}`);
    void loop();
  }

  function retireSession() {
    if (termClose) termClose.disabled = true;
    showReconnect(false);
    if (!session) return;
    cleanup.set(session, { inflight: null });
    clearInput();
    closed = true;
    session = null;
  }

  window.addEventListener("resize", () => {
    if (opened && terminalVisible()) fit.fit();
  });
  window.addEventListener("summrise:terminal-view", presentTerminal);

  // A session may already be running when this page loads — the console can have opened it, or
  // this panel was reloaded. Attach the explicitly selected Session and read from the beginning of
  // what the device retained. Only a page with no explicit selection may attach the first session;
  // New pty remains the way to start another.
  async function attachExisting() {
    const generation = viewGeneration;
    const retry = document.getElementById("term-retry");
    if (retry) retry.hidden = true;
    let answer;
    try {
      answer = await call("/api/terminal", {}, true);
      if (!Array.isArray(answer) && !Array.isArray(answer && answer.sessions)) {
        throw new Error("invalid terminal list");
      }
    } catch {
      // The startup list cannot reclaim the view after a New or Close action.
      if (generation !== viewGeneration) return;
      if (retry) retry.hidden = false;
      status("Could not refresh live terminals; selected Session state is unknown.");
      return;
    }
    // The startup list cannot reclaim the view after a New or Close action.
    if (generation !== viewGeneration) return;
    // The route answers `{sessions:[…]}`; an older build answered a bare array. Accept both, so a
    // panel reload attaches to a live session instead of silently leaving the canvas empty.
    const list = Array.isArray(answer) ? answer : answer.sessions;
    const pane = document.getElementById("terminal-pane");
    const selected = pane && pane.getAttribute ? pane.getAttribute("data-session") : null;
    if (!selected && list.length === 0) return;
    const attached = selected
      ? list.find((entry) => entry && entry.id === selected)
      : list[0];
    if (!attached || !attached.id) {
      if (selected) status(`selected session ${selected} is not live`);
      return;
    }
    session = attached.id;
    cursor = 0;
    closed = false;
    term.reset();
    open();
    presentTerminal();
    showReconnect(false);
    status(`${attached.kind || "session"} ${attached.id} · live`);
    void loop();
  }

  document.getElementById("term-pty").addEventListener("click", () => create("pty"));
  document.getElementById("term-empty-pty")?.addEventListener("click", () => create("pty"));
  document.getElementById("term-serial").addEventListener("click", () => create("serial"));
  document.getElementById("term-close").addEventListener("click", close);
  document.getElementById("term-retry").addEventListener("click", () => void attachExisting());
  document.getElementById("term-reconnect")?.addEventListener("click", reconnect);
  void attachExisting();
})();
