/**
 * The Files diff pane (panel-retirement G5): in device-local context only, the bounded
 * before/after diff of the open file against the copy its work session captured before
 * its first write, from the retained loopback endpoint the old panel consumed
 * (`GET /api/panel/files/diff?path=&session=`).
 *
 * The pane exists only where the device itself served this page: without the
 * bootstrapped panel token it renders nothing, so a console-served copy of the same
 * bundle keeps today's Files page unchanged. The token is a hint, not a credential -
 * every request still carries it in the panel header and the endpoint re-authorizes
 * (loopback + token) per request. Each typed code maps to a bilingual sentence with a
 * next step; the endpoint's `detail` is a fixed next-action word with no host path or
 * file text, so it is shown in a visible "machine's answer" disclosure under the line.
 * Diff text is painted as text, never markup: a line carrying tags stays literal.
 */
import { useEffect, useId, useRef, useState } from "react";
import {
  deviceLocalPanelToken,
  fetchBootstrapPanelToken,
  isDeviceLocalPath,
  isLocalScope
} from "./deviceLocal";
import { useTr } from "./local/locale";
import { fetchWithTimeout } from "./net/timeouts";

type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

/// The default door for the loopback reads: the global fetch, bounded as an ordinary read.
/// Module level, so a render does not hand effects a new function identity.
const loopbackRead: FetchFn = (input, init) => fetchWithTimeout(input, init, "read");

type DiffKind = "context" | "added" | "removed";
type DiffLine = { kind: DiffKind; text: string };
type FileDiff = { lines: DiffLine[]; truncated: boolean; newFile: boolean };

/** What the pane shows: a status sentence, and the last good diff when one was painted. */
type PaneState = {
  phase: "idle" | "loading" | "ready" | "refused" | "failed";
  sentence: string;
  diff: FileDiff | null;
  /** The device's own fixed next-action sentence, shown in a visible disclosure when present. */
  detail: string | null;
};

/**
 * The endpoint's refusal vocabulary in the pane's own bilingual words, each with the next step.
 * Mirrors the old panel's `FILES_DIFF_REFUSALS` and adds the action the operator needs.
 */
const DIFF_REFUSALS: Readonly<Record<string, { zh: string; en: string }>> = {
  unauthorized: {
    zh: "本机面板授权未被接受。请刷新页面后重试。",
    en: "The panel authorization was not accepted. Refresh the page and try again."
  },
  loopback_only: {
    zh: "只能在运行这台机器的电脑上的本机页面查看差异。",
    en: "The diff is available only from the local page on this machine."
  },
  host_not_allowed: {
    zh: "本机页面只接受回环地址（127.0.0.1 / localhost）的差异请求；请在运行这台机器的电脑上打开本机页面后重试。",
    en: "The local page accepts diff requests only over the loopback address (127.0.0.1 / localhost); open the local page on this machine and try again."
  },
  bad_query: {
    zh: "会话名格式不正确。请使用简短的会话标识或 machine 后重试。",
    en: "The session name is malformed. Use a short session id or machine, then try again."
  },
  bad_path: {
    zh: "路径必须是工作区内的相对路径。请重新打开文件后重试。",
    en: "The path must be a relative path inside the workspace. Reopen the file and try again."
  },
  outside_workspace: {
    zh: "这个路径在工作区之外，无法比较。请打开工作区内的文件。",
    en: "The path resolves outside the workspace, so it cannot be diffed. Open a file inside the workspace."
  },
  not_found: {
    zh: "工作区里已经没有这个文件。请刷新文件列表后再试。",
    en: "The workspace no longer has this file. Refresh the file list and try again."
  },
  no_baseline: {
    zh: "本次启动还没有这个文件的写入基线。请在当前会话里保存一次这个文件，然后再查看差异。",
    en: "There is no write baseline for this file in this boot. Save the file once in this session, then show the change again."
  },
  not_text: {
    zh: "这个文件不是 UTF-8 文本，无法比较。请改用文本文件后重试。",
    en: "The file is not UTF-8 text, so it cannot be diffed. Use a text file and try again."
  },
  too_large: {
    zh: "文件太大，无法比较。请换一个较小的文件后重试。",
    en: "The file is too large to diff. Use a smaller file and try again."
  },
  files_unavailable: {
    zh: "工作区暂时读不出来。请确认机器在线后重试。",
    en: "The workspace could not be read. Check that the machine is online, then try again."
  }
};

const DIFF_KINDS: readonly DiffKind[] = ["context", "added", "removed"];

/**
 * A workspace-relative path with no empty, `.` or `..` component - the same rule the
 * panel applied before asking, so a path the endpoint would refuse is never sent.
 */
function normalizedFilesPath(value: string): string | null {
  if (value.includes("\0")) return null;
  if (value === "") return "";
  const parts = value.split("/");
  if (parts.some((part) => part === "" || part === "." || part === "..")) return null;
  return parts.join("/");
}

/**
 * Only the bounded wire shape enters the pane: schema 1, the requested path and
 * session echoed back, honest booleans, and lines of the three kinds with string
 * text. Anything else is an invalid answer, not a diff.
 */
function validFileDiff(
  answer: unknown,
  requestedPath: string,
  requestedSession: string
): FileDiff | null {
  if (typeof answer !== "object" || answer === null) return null;
  const view = answer as Record<string, unknown>;
  if (view.schema_version !== 1) return null;
  if (typeof view.path !== "string" || normalizedFilesPath(view.path) !== normalizedFilesPath(requestedPath)) {
    return null;
  }
  if (view.session !== requestedSession) return null;
  if (view.baseline !== "available" && view.baseline !== "none") return null;
  if (typeof view.new_file !== "boolean" || typeof view.truncated !== "boolean") return null;
  if (!Array.isArray(view.lines)) return null;
  const lines: DiffLine[] = [];
  for (const line of view.lines) {
    if (typeof line !== "object" || line === null) return null;
    const candidate = line as Record<string, unknown>;
    if (typeof candidate.kind !== "string" || !(DIFF_KINDS as readonly string[]).includes(candidate.kind)) {
      return null;
    }
    if (typeof candidate.text !== "string") return null;
    lines.push({ kind: candidate.kind as DiffKind, text: candidate.text });
  }
  return { lines, truncated: view.truncated, newFile: view.new_file };
}

/** The painted text: one signed line per diff line, joined as plain text. */
function paintDiff(diff: FileDiff): string {
  return diff.lines
    .map((line) => `${line.kind === "added" ? "+ " : line.kind === "removed" ? "- " : "  "}${line.text}`)
    .join("\n");
}

/** The ready sentence: a truncated window is explicitly partial, never the whole change. */
function readySentence(diff: FileDiff, tr: (zh: string, en: string) => string): string {
  if (diff.newFile) {
    return tr(
      `本次会话新建的文件——所有行都是新增。${diff.truncated ? "只显示前 200 行差异。" : ""}`,
      `New file in this session — every line was added.${diff.truncated ? " First 200 diff lines only." : ""}`
    );
  }
  return diff.truncated
    ? tr("差异已就绪——只显示前 200 行差异。", "Workspace diff ready — first 200 diff lines only.")
    : tr("差异已就绪。", "Workspace diff ready.");
}

/**
 * What this session changed in the open file. Rendered by the Files page under a text
 * file in the workspace root; keyed by path there, so a new file starts closed again.
 */
export function FileDiffPane({
  path,
  fetchFn
}: {
  path: string;
  /** Test seam for the loopback calls; production uses the global fetch. */
  fetchFn?: FetchFn;
}) {
  const tr = useTr();
  const [token, setToken] = useState<string | null>(() => deviceLocalPanelToken());
  // Local-first entry: no panel token exists; the loopback page gate is the proof.
  const localFirst = isLocalScope();
  const [session, setSession] = useState("machine");
  const [pane, setPane] = useState<PaneState>({ phase: "idle", sentence: "", diff: null, detail: null });
  const generation = useRef(0);
  const sessionInputId = useId();

  // The boot fetch in main.tsx usually lands first; asking again here shares that one
  // mint+redeem through the cache, and outside the device-local mount it never asks.
  useEffect(() => {
    if (token || localFirst) return;
    const pathname = window.location.pathname;
    if (!isDeviceLocalPath(pathname)) return;
    let live = true;
    void fetchBootstrapPanelToken(pathname, fetchFn).then((bootstrapped) => {
      if (live && bootstrapped) setToken(bootstrapped);
    });
    return () => {
      live = false;
    };
  }, [token, fetchFn, localFirst]);

  if (!token && !localFirst) return null;

  const doFetch = fetchFn ?? loopbackRead;

  const showDiff = async () => {
    const sid = session.trim() || "machine";
    const normalized = normalizedFilesPath(path);
    const gen = ++generation.current;
    if (normalized === null || normalized === "") {
      setPane((current) => ({
        phase: "failed",
        sentence: tr(
          "无法加载差异：这个路径不是工作区文件。",
          "Diff could not be loaded: the path is not a workspace file."
        ),
        diff: current.diff,
        detail: null
      }));
      return;
    }
    setPane((current) => ({
      phase: "loading",
      sentence: tr("正在加载工作区差异…", "Loading workspace diff…"),
      diff: current.diff,
      detail: null
    }));
    try {
      const response = await doFetch(
        `/api/panel/files/diff?path=${encodeURIComponent(normalized)}&session=${encodeURIComponent(sid)}`,
        {
          headers: { ...(token ? { "x-summrise-panel": token } : {}), accept: "application/json" },
          cache: "no-store"
        }
      );
      if (generation.current !== gen) return;
      if (!response.ok) {
        let code: string | null = null;
        let serverDetail: string | null = null;
        try {
          const body = (await response.json()) as { error?: unknown; detail?: unknown };
          if (typeof body?.error === "string") code = body.error;
          if (typeof body?.detail === "string" && body.detail.trim() !== "") {
            serverDetail = body.detail.trim();
          }
        } catch {
          code = null;
        }
        if (generation.current !== gen) return;
        const mapped = code !== null ? DIFF_REFUSALS[code] : undefined;
        // A typed refusal (notably no_baseline and not_text) keeps the last good diff
        // painted under its sentence. Any 4xx or named code is the machine answering:
        // never blame the connection for it.
        if (mapped !== undefined) {
          setPane((current) => ({
            phase: "refused",
            sentence: tr(`查看差异被拒绝：${mapped.zh}`, `Diff refused: ${mapped.en}`),
            diff: current.diff,
            detail: serverDetail
          }));
        } else if (code !== null || (response.status >= 400 && response.status < 500)) {
          setPane((current) => ({
            phase: "refused",
            sentence:
              code !== null
                ? tr(
                    `机器拒绝了查看差异（${code}）。请检查路径与会话后重试。`,
                    `The machine refused the diff (${code}). Check the path and session, then try again.`
                  )
                : tr(
                    `机器拒绝了查看差异（HTTP ${response.status}）。请检查路径与会话后重试。`,
                    `The machine refused the diff (HTTP ${response.status}). Check the path and session, then try again.`
                  ),
            diff: current.diff,
            detail: serverDetail ?? code
          }));
        } else {
          setPane((current) => ({
            phase: "failed",
            sentence: tr(
              `本机服务没有返回差异（HTTP ${response.status}）。请稍后重试。`,
              `The local service did not return a diff (HTTP ${response.status}). Try again shortly.`
            ),
            diff: current.diff,
            detail: serverDetail
          }));
        }
        return;
      }
      const diff = validFileDiff(await response.json(), normalized, sid);
      if (generation.current !== gen) return;
      if (!diff) {
        setPane((current) => ({
          phase: "failed",
          sentence: tr(
            "无法加载差异：机器的应答格式不正确。请稍后重试。",
            "Diff could not be loaded: the machine returned an invalid answer. Try again shortly."
          ),
          diff: current.diff,
          detail: null
        }));
        return;
      }
      setPane({ phase: "ready", sentence: readySentence(diff, tr), diff, detail: null });
    } catch {
      if (generation.current !== gen) return;
      setPane((current) => ({
        phase: "failed",
        sentence: tr(
          "无法加载差异。请检查机器是否在线，然后重试。",
          "Diff could not be loaded. Check that the machine is online, then try again."
        ),
        diff: current.diff,
        detail: null
      }));
    }
  };

  const closeDiff = () => {
    generation.current += 1;
    setPane({ phase: "idle", sentence: "", diff: null, detail: null });
  };

  return (
    <section className="files-diff" aria-label={tr("本次会话的文件更改", "File change in session")}>
      <h4>{tr("本次会话的更改", "Change in this session")}</h4>
      <p className="hint">
        {tr(
          "查看工作会话在这个文件里改了什么：与它首次写入前在这台机器上保存的副本比较。",
          "What the work session changed in this file, compared with the copy it captured before its first write on this machine."
        )}{" "}
        {tr(
          "差异有上限：只读取当前文件的前 64 KiB、显示前 200 行差异；超过上限会显示为节选并说明。不是 UTF-8 文本的文件会被拒绝。",
          "The diff is bounded: the first 200 diff lines, read from the first 64 KiB of the current file — a change larger than that is shown cut, and said so. A file that is not UTF-8 text is refused."
        )}{" "}
        {tr("会话之外的写入归到", "Writes made outside any session are attributed to")}{" "}
        <span className="mono">machine</span>。
      </p>
      <div className="files-actions">
        <label htmlFor={sessionInputId}>
          {tr("工作会话", "Work session")}{" "}
          <input
            id={sessionInputId}
            value={session}
            onChange={(event) => setSession(event.target.value)}
          />
        </label>
        <button
          type="button"
          className="mini primary"
          disabled={pane.phase === "loading"}
          onClick={() => void showDiff()}
        >
          {pane.phase === "loading" ? tr("加载中…", "Loading…") : tr("查看更改", "Show change")}
        </button>
        {pane.diff && (
          <button type="button" className="mini" onClick={closeDiff}>
            {tr("关闭", "Close")}
          </button>
        )}
      </div>
      {pane.sentence && (
        <p className="files-diff-status" role="status" data-state={pane.phase}>
          {pane.sentence}
        </p>
      )}
      {pane.detail !== null && (
        <details className="error-answer" data-lf-diff-answer="true">
          <summary>{tr("机器的原始应答", "The machine's answer")}</summary>
          <p>{pane.detail}</p>
        </details>
      )}
      {pane.diff && (
        <pre
          className="files-diff-text"
          tabIndex={0}
          aria-label={tr("工作区差异文本", "Workspace diff text")}
        >
          {paintDiff(pane.diff)}
        </pre>
      )}
    </section>
  );
}
