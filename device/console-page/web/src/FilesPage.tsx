import {
  Fragment,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent
} from "react";
import { PageHeading } from "./PageHeading";
import { message } from "./format";
import { Modal } from "./Modal";
import { useRequestGate } from "./requests";
import { downloadFile } from "./download";
import { FileDiffPane } from "./FileDiffPane";
import { callTool, ToolError, type Grant } from "./terminal";
import { jsonRpcFailureSentence } from "./jsonRpcFailure";
import { ErrorLine } from "./ui/ErrorLine";
import { Skeleton } from "./ui/Skeleton";
import { tr, useTr } from "./local/locale";
import "./styles/records.css";

/** What a listed entry is: the three values `files.list`'s `kind` can take. */
type Kind = "file" | "directory" | "other";

/** One entry of a directory, as `files.list` returns it; `len` is 0 for anything but a file. */
type Entry = { name: string; kind: Kind; len: number };

/**
 * The file that is open.
 *
 * A text file is editable; a refused UTF-8 read is kept as the device's sentence, because a binary
 * file is a fact about the file rather than a failure of the page; a file over the device's read cap
 * has its own state, because the cap applies to base64 too and no action can work; and a base64 read
 * is bytes to download, never a textarea the operator could mistake for text.
 */
type Open =
  | { path: string; mode: "text"; text: string; saved: string }
  | { path: string; mode: "refused"; sentence: string }
  | { path: string; mode: "too-large"; len: number | null; sentence: string | null }
  | { path: string; mode: "base64"; data: string };

/**
 * One failure line.
 *
 * `text` is the page's own sentence: what failed and what the operator can do next. `detail` is the
 * route's answer kept as the line's title, where the device's words stay available as evidence
 * without becoming the page's voice.
 */
type Failure = { text: string; detail?: string };

/// The device's cap on one `files.read`/`files.write` payload; uploads are refused here first.
const MAX_FILE_BYTES = 1024 * 1024;

/**
 * The most entries the page loads into one folder view.
 *
 * The device pages `files.list` at 1000 entries per call; following `next_offset` lets a folder
 * just over that cap open instead of failing. This page-side bound keeps an enormous directory
 * from becoming an unbounded chain of calls and DOM rows; past it the page says the count and
 * points to the terminal instead of pretending the folder is unreadable or silently truncating it.
 */
const MAX_LISTED_ENTRIES = 5000;

/** One page of `files.list`; see the capability's paged answer. */
type Listing = { entries: Entry[]; total: number; nextOffset: number | null };

/** Parse one paged `files.list` answer; an unexpected shape is an error, never an empty folder. */
function parseListing(raw: string): Listing {
  const parsed: unknown = JSON.parse(raw);
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("The machine returned an unexpected files listing.");
  }
  const page = parsed as { entries?: unknown; total?: unknown; next_offset?: unknown };
  if (
    !Array.isArray(page.entries) ||
    typeof page.total !== "number" ||
    !Number.isInteger(page.total) ||
    page.total < 0 ||
    (page.next_offset !== null &&
      (typeof page.next_offset !== "number" ||
        !Number.isInteger(page.next_offset) ||
        page.next_offset <= 0))
  ) {
    throw new Error("The machine returned an unexpected files listing.");
  }
  return {
    entries: page.entries as Entry[],
    total: page.total,
    nextOffset: page.next_offset as number | null
  };
}

/**
 * The device's files root, as a page.
 *
 * Files are device state, so this goes through the same grant as the terminal, the browser, memory,
 * monitors and runs: `files.list` for a directory, `files.read`/`files.write` for one file and
 * `files.mkdir` for a new folder. There is no console route. The device has no delete or rename
 * tool, so the page offers neither and says so.
 *
 * A UTF-8 read that the device refuses is the signal that the bytes are not text: the page shows the
 * device's sentence and offers the same file as base64, which it downloads unchanged instead of
 * painting mojibake into an editor. The 1 MiB read cap is a separate state: it applies to both
 * encodings, so an over-cap file is reported as a fact with no action that must fail. Every read is
 * gated so the newest listing or file wins; a failed listing keeps the previous one where it is.
 */
export function FilesPage({
  grant,
  deviceOnline,
  hidden = false,
  onDirtyChange,
  leaveRequest
}: {
  grant: Grant;
  /**
   * The machine's reachability from the fleet read, as the Terminal page takes it. `undefined` is
   * "no opinion" and is treated as online; only `false` is a fact.
   */
  deviceOnline?: boolean;
  /** Kept mounted but out of sight while another local-tools tab is active (draft protection). */
  hidden?: boolean;
  /** Reports whether an unsaved editor draft exists, so the drawer can guard closes/tab switches. */
  onDirtyChange?: (dirty: boolean) => void;
  /**
   * An outside leave request (drawer close / tab switch): when a draft is dirty this opens the same
   * "Discard unsaved changes?" question; confirming runs `commit`. A new object identity is a new
   * request (the caller mints a fresh token each time).
   */
  leaveRequest?: { token: number; commit: () => void } | null;
}) {
  const t = useTr();
  const offline = deviceOnline === false;
  // Files are read from one of the operator-configured roots. `workspace` is the default and the
  // only one always present; `shared` is H:\tmp-style storage that the device exposes only when
  // `--files-shared-root` was set. The page does not guess: sending `shared` to a device without it
  // returns the device's sentence, which is the honest answer.
  const [root, setRoot] = useState<"workspace" | "shared">("workspace");
  const [dir, setDir] = useState("");
  const [entries, setEntries] = useState<Entry[]>([]);
  /** The client-side filter over the listing; a folder with 900 names is not read by scrolling. */
  const [filter, setFilter] = useState("");
  const [note, setNote] = useState(() => readingRoot());
  const [loadingDir, setLoadingDir] = useState(false);
  const [listError, setListError] = useState<Failure | null>(null);
  // The root's first listing failed: there is no folder here that a write could target. Only the
  // first read sets this — a failed refresh leaves the previous readable listing (and its write
  // controls) where they are. A successful listing, a new root, or a new grant clears it.
  const [rootUnreadable, setRootUnreadable] = useState(false);
  /**
   * The folder is larger than the display bound. The first `MAX_LISTED_ENTRIES` entries are still
   * shown (so subfolders stay reachable and writes remain available); only the rest are omitted.
   */
  const [listingTruncated, setListingTruncated] = useState<{ total: number } | null>(null);
  /** `shared` was asked for on a device that has no shared root configured; the fix is Workspace. */
  const [sharedUnavailable, setSharedUnavailable] = useState(false);

  const [open, setOpen] = useState<Open | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [fileError, setFileError] = useState<Failure | null>(null);
  const [saving, setSaving] = useState(false);
  /** The close question is up: the editor is dirty, and Close must not drop the draft silently. */
  const [closing, setClosing] = useState(false);
  const afterDiscard = useRef<(() => void) | null>(null);

  const [folderName, setFolderName] = useState("");
  const [creating, setCreating] = useState(false);
  const [uploading, setUploading] = useState(false);
  /** A chosen upload whose name already exists here; the write waits for an explicit overwrite. */
  const [pendingUpload, setPendingUpload] = useState<{
    file: File;
    name: string;
    path: string;
    folder: string;
  } | null>(null);
  const [actionNote, setActionNote] = useState<string | null>(null);
  const [actionError, setActionError] = useState<Failure | null>(null);

  // Whether this grant has produced a listing yet. A failed first read has nothing to keep showing;
  // a failed refresh must leave the previous entries (and the directory they belong to) where they
  // are, so `dir` changes only when a listing succeeds.
  const listed = useRef(false);
  // The directory the page is *showing*, readable from an action that started in an earlier render.
  // A save or upload must not read a folder the operator has already left.
  const dirRef = useRef("");
  // Delayed callbacks must still belong to this grant/root and an online view.
  const viewRef = useRef({ grant, root, offline });
  viewRef.current = { grant, root, offline };
  // The listing and the open file are different views: a refresh must not discard a file read that
  // is still on the wire, and opening a file must not cancel a listing.
  const listGate = useRequestGate();
  const fileGate = useRequestGate();
  // One epoch for mutations in this view, independent of list/file read ordering. Invalidating it
  // does not cancel a write already sent; it prevents its late reply from updating another view.
  const mutationGate = useRequestGate();
  const mutationEpoch = useRef(0);

  const rootArg = root === "workspace" ? {} : { root };
  const read = useCallback(
    async (wanted: string) => {
      if (viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      const ticket = listGate.begin();
      setLoadingDir(true);
      setListError(null);
      try {
        const rows: Entry[] = [];
        let offset = 0;
        let truncatedTotal: number | null = null;
        for (;;) {
          if (viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
          const raw = await callTool(
            grant,
            "files.list",
            root === "workspace" ? { path: wanted, offset } : { path: wanted, root, offset }
          );
          if (listGate.stale(ticket)) return;
          const page = parseListing(raw);
          if (page.total > MAX_LISTED_ENTRIES) {
            // Keep what fits of the page instead of throwing the listing away; the banner names the
            // real total and the folder/subfolders stay browsable.
            const room = Math.max(0, MAX_LISTED_ENTRIES - rows.length);
            rows.push(...page.entries.slice(0, room));
            truncatedTotal = page.total;
            break;
          }
          rows.push(...page.entries);
          if (page.nextOffset === null) break;
          if (page.nextOffset <= offset) {
            throw new Error("The machine returned a files listing that does not advance.");
          }
          offset = page.nextOffset;
        }
        listed.current = true;
        setRootUnreadable(false);
        setSharedUnavailable(false);
        setListingTruncated(truncatedTotal !== null ? { total: truncatedTotal } : null);
        // The device sorts by name; the page's order is the file manager's: folders, files, then
        // the entries it cannot open.
        rows.sort(entryOrder);
        setEntries(rows);
        setFilter("");
        setDir(wanted);
        dirRef.current = wanted;
        setNote(listNote(rows, tr));
      } catch (cause) {
        if (listGate.stale(ticket)) return;
        // The previous listing stays, and its breadcrumb still says where it is. Only a first read
        // has no note to keep, and only a first read leaves no folder a write could target.
        const refused = cause instanceof ToolError && cause.fromDevice;
        const sharedMissing =
          root === "shared" && refused && /no shared root is configured/i.test(message(cause));
        setSharedUnavailable(sharedMissing);
        if (!listed.current) {
          setNote(tr("无法读取这台电脑上的文件。", "The machine's files could not be read."));
          setRootUnreadable(true);
        }
        const rpc = jsonRpcFailureSentence(cause, t);
        const text = sharedMissing
          ? tr(
              "这台机器没有启用共享文件夹。请把“根目录”切回“工作区”；如需共享目录，请在设备启动参数中配置 --files-shared-root。",
              "No shared folder is configured on this machine. Switch Root back to Workspace; to enable one, configure --files-shared-root in the device's launch arguments."
            )
          : refused
            ? rpc ??
              (wanted === ""
              ? tr(
                  "机器无法读取文件根目录。请刷新列表后重试。",
                  "The machine could not read the files root. Refresh the list to try again."
                )
              : tr(
                  `机器无法读取文件夹 ${displayFile(wanted)}。请刷新列表后重试。`,
                  `The machine could not read the folder ${displayFile(wanted)}. Refresh the list to try again.`
                ))
            : wanted === ""
              ? tr(
                  "无法读取文件根目录。请刷新列表，或检查机器是否在线。",
                  "The files root could not be read. Refresh the list, or check that the machine is online."
                )
              : tr(
                  `无法读取文件夹 ${displayFile(wanted)}。请刷新列表，或检查机器是否在线。`,
                  `The folder ${displayFile(wanted)} could not be read. Refresh the list, or check that the machine is online.`
                );
        setListError({
          text,
          detail: sharedMissing ? undefined : message(cause)
        });
      } finally {
        if (!listGate.stale(ticket)) setLoadingDir(false);
      }
    },
    [grant, listGate, root]
  );

  const switchRoot = (next: "workspace" | "shared") => {
    if (next === root) return;
    listGate.begin();
    fileGate.begin();
    mutationEpoch.current = mutationGate.begin();
    listed.current = false;
    dirRef.current = "";
    setRoot(next);
    setDir("");
    setEntries([]);
    setOpen(null);
    setOpening(null);
    setFileError(null);
    setClosing(false);
    setListError(null);
    setRootUnreadable(false);
    setListingTruncated(null);
    setSharedUnavailable(false);
    setPendingUpload(null);
    setNote(readingRoot());
  };

  // Only a grant/root change replaces the tree and its draft. Reachability is a read boundary,
  // not permission to discard work the operator has not saved.
  useEffect(() => {
    afterDiscard.current = null;
    listed.current = false;
    dirRef.current = "";
    setDir("");
    setEntries([]);
    setFilter("");
    setNote(readingRoot());
    setListError(null);
    setRootUnreadable(false);
    setListingTruncated(null);
    setSharedUnavailable(false);
    setPendingUpload(null);
    setOpen(null);
    setOpening(null);
    setFileError(null);
    setClosing(false);
    setFolderName("");
  }, [grant, root]);

  useEffect(() => {
    listGate.begin();
    fileGate.begin();
    mutationEpoch.current = mutationGate.begin();
    setOpening(null);
    setSaving(false);
    setCreating(false);
    setUploading(false);
    setActionNote(null);
    setActionError(null);
    if (offline) {
      if (!listed.current) setNote(tr("无法读取它的文件。", "Its files cannot be read."));
      setLoadingDir(false);
      return;
    }
    if (!listed.current) setNote(readingRoot());
    void read(dirRef.current);
  }, [read, listGate, fileGate, mutationGate, offline]);

  const closeViewer = () => {
    // A read still on the wire must not reopen what the operator just closed.
    fileGate.begin();
    setOpening(null);
    setOpen(null);
    setFileError(null);
    setClosing(false);
  };

  // A file over the cap is a fact the page can state without a device call: `files.read` enforces
  // the same cap for UTF-8 and base64, so neither a read nor a download can succeed. Beginning a new
  // file epoch drops a read that is still on the wire, so it cannot paint over this card.
  const showTooLarge = (path: string, len: number | null, sentence: string | null) => {
    fileGate.begin();
    setOpening(null);
    setFileError(null);
    setOpen({ path, mode: "too-large", len, sentence });
  };

  const openText = async (path: string) => {
    if (viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
    const ticket = fileGate.begin();
    setOpening(path);
    setFileError(null);
    try {
      const text = await callTool(grant, "files.read", { path, ...rootArg });
      if (fileGate.stale(ticket)) return;
      // A textarea's value uses LF; normalising here keeps a CRLF file from looking dirty on the
      // first render, when nothing has been edited yet.
      const normalized = normalizeNewlines(text);
      setOpen({ path, mode: "text", text: normalized, saved: normalized });
    } catch (cause) {
      if (fileGate.stale(ticket)) return;
      const sentence = message(cause);
      if (isTooLargeRefusal(sentence)) {
        // The file grew past the cap after the listing, or the listing's size was unavailable.
        showTooLarge(path, null, sentence);
      } else if (isFileRefusal(sentence)) {
        // The device answered — this file is not UTF-8 text. Show its sentence and let the operator
        // ask for the bytes instead. It is not an error page.
        setOpen({ path, mode: "refused", sentence });
      } else {
        setOpen(null);
        setFileError({
          text: tr(
            `无法打开文件 ${displayFile(path)}。请重试。`,
            `The file ${displayFile(path)} could not be opened. Try again.`
          ),
          detail: sentence
        });
      }
    } finally {
      if (!fileGate.stale(ticket)) setOpening(null);
    }
  };

  const openBase64 = async (path: string) => {
    if (viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
    const ticket = fileGate.begin();
    setOpening(path);
    setFileError(null);
    try {
      const data = await callTool(grant, "files.read", { path, encoding: "base64", ...rootArg });
      if (fileGate.stale(ticket)) return;
      setOpen({ path, mode: "base64", data });
    } catch (cause) {
      if (fileGate.stale(ticket)) return;
      const sentence = message(cause);
      if (isTooLargeRefusal(sentence)) {
        // Base64 cannot read it either: leave the cap fact and no action that must fail.
        showTooLarge(path, null, sentence);
        return;
      }
      // The refusal card stays where it is: this second read failing is extra information, not a
      // reason to throw away the sentence the device gave for the first one.
      setFileError({
        text: tr(
          `无法以 base64 读取文件 ${displayFile(path)}。请重试。`,
          `The file ${displayFile(path)} could not be read as base64. Try again.`
        ),
        detail: sentence
      });
    } finally {
      if (!fileGate.stale(ticket)) setOpening(null);
    }
  };

  /// Open a listed file. The size from the listing is checked before the device is called, so an
  /// over-cap file never asks for a read that cannot succeed; a directory is just a listing.
  const openEntry = (entry: Entry) => {
    const path = childPath(dir, entry.name);
    if (entry.kind === "directory") {
      void read(path);
      return;
    }
    requestReplace(() => {
      if (entry.len > MAX_FILE_BYTES) {
        showTooLarge(path, entry.len, null);
        return;
      }
      void openText(path);
    });
  };

  const save = async () => {
    if (offline || saving || opening !== null || !open || open.mode !== "text") return;
    const ticket = mutationEpoch.current;
    const path = open.path;
    const content = open.text;
    setSaving(true);
    setFileError(null);
    setActionError(null);
    setActionNote(null);
    try {
      const answer = JSON.parse(
        await callTool(grant, "files.write", { path, content, ...rootArg })
      ) as { path: string; bytes: number };
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      // The text may have moved on while the write was on the wire; only the bytes that were sent
      // are saved, and `text` is left as the operator now has it.
      setOpen((current) =>
        current && current.mode === "text" && current.path === path
          ? { ...current, saved: content }
          : current
      );
      setActionNote(
        tr(
          `已保存 ${displayFile(path)}（${bytes(answer.bytes)}）。`,
          `Saved ${displayFile(path)} (${bytes(answer.bytes)}).`
        )
      );
      // The listing shows the old size; re-read it only when it is still the folder on screen.
      if (parentOf(path) === dirRef.current) await read(dirRef.current);
    } catch (cause) {
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      const sentence = message(cause);
      // A definite refusal (the machine answered) cannot be fixed by pressing Save again; a lost
      // response cannot prove the write did not happen. Say which one it was and what to do next,
      // and keep the draft in the editor either way.
      const refused = cause instanceof ToolError && (cause.fromDevice || cause.status === 200);
      const rpc = jsonRpcFailureSentence(cause, t);
      const text = !refused
        ? tr(
            `没有收到保存 ${displayFile(path)} 的确认：连接中断或本机服务可能正在重启。草稿仍在编辑器里；请刷新文件列表查看大小，确认是否已保存，再决定是否重试。`,
            `Saving ${displayFile(path)} was not confirmed: the connection dropped or the local service may be restarting. Your draft is still here; refresh the file list to see whether it was saved before deciding to try again.`
          )
        : rpc !== null
          ? rpc
          : isTooLargeRefusal(sentence)
          ? tr(
              `无法保存 ${displayFile(path)}：内容超过这台机器的 1 MiB 上限，因此没有写入。草稿仍在编辑器里；请删减内容，或把大文件保存到这台电脑上的其他位置。`,
              `The file ${displayFile(path)} could not be saved: its content is over this machine's 1 MiB cap, so nothing was written. Your draft is still here; shorten the content, or save a large file elsewhere on this computer.`
            )
          : sentence.includes("parent directory does not exist")
            ? tr(
                `无法保存 ${displayFile(path)}：它所在的文件夹已不存在（可能被移动或删除），因此没有写入。草稿仍在编辑器里；请重新选择或创建文件夹后再保存。`,
                `The file ${displayFile(path)} could not be saved: its folder no longer exists (it may have been moved or deleted), so nothing was written. Your draft is still here; choose or create the folder again, then save.`
              )
            : sentence.includes("the path is not a directory")
              ? tr(
                  `无法保存 ${displayFile(path)}：路径中的某一级已不是文件夹，因此没有写入。草稿仍在编辑器里；请重新打开这个文件所在的文件夹后再试。`,
                  `The file ${displayFile(path)} could not be saved: part of its path is no longer a folder, so nothing was written. Your draft is still here; reopen the folder and try again.`
                )
              : tr(
                  `无法保存 ${displayFile(path)}：机器拒绝了写入，因此没有写入。草稿仍在编辑器里；请查看下面的机器原始应答，检查路径与权限后重试。`,
                  `The file ${displayFile(path)} could not be saved: the machine refused the write, so nothing was written. Your draft is still here; read the machine's answer below, check the path and permissions, then try again.`
                );
      setFileError({ text, detail: sentence });
    } finally {
      if (!mutationGate.stale(ticket) && viewRef.current.grant === grant && viewRef.current.root === root && !viewRef.current.offline) setSaving(false);
    }
  };

  const createFolder = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    // Enter can submit the form while the submit button is disabled; the unreadable root must not
    // turn that into the same device refusal a second time.
    if (rootUnreadable || offline || creating) return;
    const ticket = mutationEpoch.current;
    const name = folderName.trim();
    const problem = nameProblem(name, tr);
    if (problem !== null) {
      setActionNote(null);
      setActionError({
        text: tr(
          `未创建文件夹：${problem}。`,
          "The folder was not created: " + problem + "."
        )
      });
      return;
    }
    const folder = dir;
    const path = childPath(folder, name);
    setCreating(true);
    setActionError(null);
    setActionNote(null);
    try {
      await callTool(grant, "files.mkdir", { path, ...rootArg });
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      setFolderName("");
      setActionNote(tr(`已创建 ${displayFile(path)}。`, `Created ${displayFile(path)}.`));
      if (dirRef.current === folder) await read(folder);
    } catch (cause) {
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      setActionError({
        text: tr(
          `无法创建文件夹 ${displayFile(path)}。请检查名称，然后重试。`,
          `The folder ${displayFile(path)} could not be created. Check its name, then try again.`
        ),
        detail: message(cause)
      });
    } finally {
      if (!mutationGate.stale(ticket) && viewRef.current.grant === grant && viewRef.current.root === root && !viewRef.current.offline) setCreating(false);
    }
  };

  const sendUpload = async (pending: { file: File; name: string; path: string; folder: string }) => {
    if (offline || uploading || viewRef.current.grant !== grant || viewRef.current.root !== root) return;
    const { file, name, path, folder } = pending;
    const ticket = mutationEpoch.current;
    setUploading(true);
    setActionError(null);
    setActionNote(null);
    try {
      const content = await readAsBase64(file);
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      await callTool(grant, "files.write", { path, content, encoding: "base64", ...rootArg });
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      setActionNote(
        tr(
          `已将 ${name}（${bytes(file.size)}）上传到 ${displayFile(path)}。`,
          `Uploaded ${name} (${bytes(file.size)}) to ${displayFile(path)}.`
        )
      );
      if (dirRef.current === folder) await read(folder);
    } catch (cause) {
      if (mutationGate.stale(ticket) || viewRef.current.grant !== grant || viewRef.current.root !== root || viewRef.current.offline) return;
      setActionError({
        text: tr(
          `无法上传文件 ${name}。请检查后重试。`,
          `The file ${name} could not be uploaded. Check it and try again.`
        ),
        detail: message(cause)
      });
    } finally {
      if (!mutationGate.stale(ticket) && viewRef.current.grant === grant && viewRef.current.root === root && !viewRef.current.offline) setUploading(false);
    }
  };

  const upload = async (event: ChangeEvent<HTMLInputElement>) => {
    if (rootUnreadable || offline || uploading) return;
    const input = event.currentTarget;
    const file = input.files?.[0] ?? null;
    // Clearing the selection is what lets the same name be chosen again: a real change event needs
    // a different value, and the next upload is usually the corrected file.
    input.value = "";
    if (!file) return;

    const name = file.name;
    const problem = nameProblem(name, tr);
    if (problem !== null) {
      setActionNote(null);
      setActionError({
        text: tr(
          `未上传文件：${problem}。`,
          "The file was not uploaded: " + problem + "."
        )
      });
      return;
    }
    if (file.size > MAX_FILE_BYTES) {
      // The device would refuse this too; saying it here saves the round trip and names the limit.
      setActionNote(null);
      setActionError({
        text: tr(
          `${name} 有 ${bytes(file.size)}；上传上限为 1 MiB（1,048,576 字节），因此未发送到机器。`,
          `${name} is ${bytes(file.size)}; an upload is capped at 1 MiB (1,048,576 bytes), so it was not sent to the machine.`
        )
      });
      return;
    }

    const folder = dir;
    const path = childPath(folder, name);
    // A same-name entry would be replaced silently by files.write. Ask first for a file; a folder
    // or other entry cannot be overwritten by an upload at all, so say that before sending.
    const existing = entries.find((entry) => entry.name === name);
    if (existing !== undefined && existing.kind !== "file") {
      setActionNote(null);
      setActionError({
        text: tr(
          `未上传 ${name}：这个文件夹里已有同名的${existing.kind === "directory" ? "文件夹" : "条目"}，覆盖它不会成功。请先把要上传的文件改名，再重新选择上传。`,
          `${name} was not uploaded: a ${existing.kind === "directory" ? "folder" : "entry"} with that name already exists here and cannot be overwritten. Rename the file you want to upload, then choose it again.`
        )
      });
      return;
    }
    if (existing !== undefined) {
      setActionError(null);
      setActionNote(null);
      setPendingUpload({ file, name, path, folder });
      return;
    }
    await sendUpload({ file, name, path, folder });
  };

  const confirmOverwrite = () => {
    if (pendingUpload === null) return;
    const next = pendingUpload;
    setPendingUpload(null);
    void sendUpload(next);
  };
  const cancelOverwrite = () => setPendingUpload(null);

  const trail = crumbs(dir);
  const up = parentOf(dir);
  const dirty = open !== null && open.mode === "text" && open.text !== open.saved;
  const busy = opening !== null || saving;

  // The drawer owns close/tab-switch, so it needs to know about the draft without lifting the
  // editor state. A hidden page still reports its draft.
  useEffect(() => {
    onDirtyChange?.(dirty);
    return () => {
      if (dirty) onDirtyChange?.(false);
    };
  }, [dirty, onDirtyChange]);

  // An outside leave request runs through the same discard question as the in-page actions. A
  // clean page leaves immediately; a dirty one waits for the operator's answer.
  useEffect(() => {
    if (leaveRequest === undefined || leaveRequest === null) return;
    if (dirty) {
      afterDiscard.current = leaveRequest.commit;
      setClosing(true);
    } else {
      leaveRequest.commit();
    }
    // Only a new request object re-runs this; cancelling a request does not re-trigger it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [leaveRequest]);

  // Closing, changing roots and opening another file all replace the same draft.
  const requestReplace = (next: () => void) => {
    if (dirty) {
      afterDiscard.current = next;
      setClosing(true);
      return;
    }
    next();
  };
  const cancelDiscard = () => {
    afterDiscard.current = null;
    setClosing(false);
  };
  const confirmDiscard = () => {
    const next = afterDiscard.current;
    cancelDiscard();
    closeViewer();
    next?.();
  };
  const requestClose = () => requestReplace(closeViewer);

  // Case-insensitive substring, the same reading as the Tools search: one field, no syntax.
  const needle = filter.trim().toLowerCase();
  const shown = needle === "" ? entries : entries.filter((entry) => entry.name.toLowerCase().includes(needle));

  return (
    <div className="files-page records-workspace" hidden={hidden || undefined} data-lf-files-hidden={hidden ? "true" : undefined}>
      <PageHeading
        level={2}
        title={t("文件", "Files")}
        description={t(
          "浏览这台电脑上的文件夹并编辑文本文件。",
          "Browse folders and edit text files on this machine."
        )}
        actions={
        <div className="files-actions">
          <label className="files-root">
            {t("根目录", "Root")}
            <select
              value={root}
              disabled={loadingDir || offline}
              onChange={(event) => {
                const next = event.target.value as "workspace" | "shared";
                requestReplace(() => switchRoot(next));
              }}
            >
              <option value="workspace">{t("工作区", "Workspace")}</option>
              <option value="shared">{t("共享", "Shared")}</option>
            </select>
          </label>
          <button
            type="button"
            disabled={loadingDir || offline}
            title={
              offline
                ? t(
                    "机器离线；重新连接后会刷新列表",
                    "The machine is offline; the list refreshes when it reconnects"
                  )
                : undefined
            }
            onClick={() => void read(dir)}
          >
            {loadingDir ? t("读取中…", "Reading…") : t("刷新列表", "Refresh list")}
          </button>
        </div>
        }
      />
      <div className="files-bar">
        <nav className="files-crumbs" aria-label={t("面包屑导航", "Breadcrumb")}>
          {trail.map((crumb, index) => {
            const current = index === trail.length - 1;
            return (
              <Fragment key={"crumb:" + crumb.path}>
                {index > 0 && (
                  <span className="files-crumb-sep" aria-hidden="true">
                    /
                  </span>
                )}
                {current ? (
                  // `aria-current` is scoped to one navigation set: this breadcrumb marks the
                  // location inside the "Files" navigation, while DevicePageShell's machine tab
                  // marks the page inside the machine tab list. ARIA allows one current item per
                  // set, so both may exist at once; they never compete for the same marker.
                  <span className="files-crumb-current" aria-current="location">
                    {crumb.name}
                  </span>
                ) : (
                  <button
                    type="button"
                    className="files-crumb"
                    disabled={loadingDir || offline}
                    onClick={() => void read(crumb.path)}
                  >
                    {crumb.name}
                  </button>
                )}
              </Fragment>
            );
          })}
        </nav>
      </div>

      <div className="files-workarea">
        <section className="files-browser" aria-label={t("文件夹内容", "Folder contents")} aria-busy={loadingDir}>
          {listError && <ErrorLine title={listError.detail}>{listError.text}</ErrorLine>}
          {sharedUnavailable && (
            <div className="files-shared-missing" data-lf-files-shared-missing="true">
              <button
                type="button"
                className="btn"
                data-lf-files-use-workspace="true"
                onClick={() => switchRoot("workspace")}
              >
                {t("切回工作区", "Switch to Workspace")}
              </button>
            </div>
          )}
          {listingTruncated !== null && (
            <p className="hint" role="status" data-lf-files-truncated="true">
              {t(
                `已显示前 ${entries.length} 个条目（共 ${listingTruncated.total} 个）；其余请用终端或打开子文件夹查看。`,
                `Showing the first ${entries.length} ${entries.length === 1 ? "entry" : "entries"} of ${listingTruncated.total}; use the terminal or open a subfolder for the rest.`
              )}
            </p>
          )}
          {listError && listed.current && (
            <p className="hint">
              {t(
                `正在显示 ${displayPath(dir, t)} 上次成功读取的列表。`,
                `Showing the last successful listing for ${displayPath(dir, t)}.`
              )}
            </p>
          )}
          {rootUnreadable && (
            <p className="hint">
              {sharedUnavailable
                ? t(
                    "共享根目录未配置；切回“工作区”后可以新建文件夹和上传文件。",
                    "No shared root is configured; switch to Workspace to create folders and upload files."
                  )
                : t(
                    "在根目录可以列出之前，无法使用“新建文件夹”和“上传文件”；请点“刷新”重试。",
                    "New folder and Upload a file are unavailable until this root can be listed; Refresh tries again."
                  )}
            </p>
          )}

          <div className="panel-head files-list-head">
            <h3>{t("文件夹内容", "Folder contents")}</h3>
            {(entries.length > 0 || up !== null) && (
              <label className="files-filter">
                <span className="sr-only">{t("筛选此文件夹", "Filter this folder")}</span>
                <input
                  type="search"
                  aria-label={t("筛选此文件夹", "Filter this folder")}
                  placeholder={t("筛选此文件夹", "Filter this folder")}
                  value={filter}
                  onChange={(event) => setFilter(event.target.value)}
                />
              </label>
            )}
          </div>

          <div className="files-summary">
            {loadingDir && entries.length === 0 ? (
              <Skeleton label={t("正在读取这台电脑的文件根目录", "Reading the machine's files root")}>
                {[0, 1, 2].map((row) => (
                  <Skeleton.Row key={row} />
                ))}
              </Skeleton>
            ) : (
              <p className="hint">{note}</p>
            )}
            {offline && listed.current && (
              <p className="hint" role="status">
                {t(
                  "离线期间显示上次可读取的文件夹。你的草稿会保留。",
                  "Showing the last readable folder while offline. Your draft is kept."
                )}
              </p>
            )}
          </div>

          {needle !== "" && shown.length === 0 ? (
            <div className="files-filter-empty">
              <p className="hint" role="status">
                {t(
                  `此文件夹中没有与“${filter.trim()}”匹配的条目。`,
                  `No entry matches “${filter.trim()}” in this folder.`
                )}
              </p>
              <button type="button" onClick={() => setFilter("")}>
                {t("清除筛选", "Clear filter")}
              </button>
            </div>
          ) : needle !== "" ? (
            <p className="hint" role="status">
              {t(
                `${entries.length} 个条目中有 ${shown.length} 个匹配“${filter.trim()}”。`,
                `${shown.length} of ${entries.length} ${entries.length === 1 ? "entry" : "entries"} match “${filter.trim()}”.`
              )}
            </p>
          ) : null}

          {actionNote && <p className="hint" role="status">{actionNote}</p>}
          {actionError && <ErrorLine title={actionError.detail}>{actionError.text}</ErrorLine>}

          {/* The list has no tab stop of its own: every row below is a focusable button, and
              focusing one scrolls it into view. A list is not a control. */}
          {(entries.length > 0 || up !== null) && (
            <ul className="files-list" aria-label={t("文件夹条目", "Folder entries")}>
              {up !== null && (
                <li className="files-row files-up">
                  <span className="files-glyph" aria-hidden="true">↑</span>
                  <button
                    type="button"
                    className="files-name"
                    aria-label={t("上级文件夹", "Parent folder")}
                    disabled={loadingDir || offline}
                    onClick={() => void read(up)}
                  >
                    ..
                  </button>
                  <span className="files-kind">{t("上级", "parent")}</span>
                  <span className="files-size">—</span>
                </li>
              )}
              {shown.map((entry) => (
                <li className={"files-row files-" + entry.kind} key={entry.name}>
                  <span className="files-glyph" aria-hidden="true">{KIND_GLYPH[entry.kind]}</span>
                  {entry.kind === "other" ? (
                    <span
                      className="files-name"
                      title={t(
                        "不是普通文件或文件夹；控制台无法打开它",
                        "not a regular file or folder; the console cannot open it"
                      )}
                    >
                      {entry.name}
                    </span>
                  ) : (
                    <button
                      type="button"
                      className="files-name"
                      aria-pressed={entry.kind === "file" ? open?.path === childPath(dir, entry.name) : undefined}
                      disabled={offline}
                      onClick={() => openEntry(entry)}
                    >
                      {entry.name}
                      {entry.kind === "directory" ? "/" : ""}
                    </button>
                  )}
                  <span className="files-kind">{kindLabel(entry.kind, t)}</span>
                  <span className="files-size">
                    {entry.kind === "file" ? bytes(entry.len) : "—"}
                  </span>
                </li>
              ))}
            </ul>
          )}

          <div className="files-add">
            <h3>{t("添加到此文件夹", "Add to this folder")}</h3>
            <div className="files-tools">
              <form className="files-new" onSubmit={(event) => void createFolder(event)}>
                <label htmlFor="files-new-folder">{t("新建文件夹", "New folder")}</label>
                <div className="files-new-row">
                  <input
                    id="files-new-folder"
                    value={folderName}
                    onChange={(event) => setFolderName(event.target.value)}
                    placeholder={t("名称", "name")}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <button
                    type="submit"
                    className="mini"
                    disabled={creating || folderName.trim() === "" || offline || rootUnreadable}
                    title={
                      offline
                        ? t(
                            "机器离线；重新连接后即可创建文件夹",
                            "The machine is offline; a folder can be made when it reconnects"
                          )
                        : rootUnreadable
                          ? sharedUnavailable
                            ? t(
                                "共享根目录未配置；切回“工作区”后可以创建文件夹",
                                "No shared root is configured; switch to Workspace to create folders"
                              )
                            : t(
                                "无法列出根目录；请点“刷新”重试",
                                "The root could not be listed; Refresh tries again"
                              )
                          : undefined
                    }
                  >
                    {creating ? t("正在创建…", "Creating…") : t("创建", "Create")}
                  </button>
                </div>
              </form>

              <div className="files-upload">
                <label className="upload-control">
                  {t("上传文件", "Upload a file")}
                  <input
                    id="files-upload"
                    type="file"
                    disabled={uploading || offline || rootUnreadable}
                    title={
                      offline
                        ? t(
                            "机器离线；重新连接后即可上传",
                            "The machine is offline; an upload can be sent when it reconnects"
                          )
                        : rootUnreadable
                          ? sharedUnavailable
                            ? t(
                                "共享根目录未配置；切回“工作区”后可以上传",
                                "No shared root is configured; switch to Workspace to upload"
                              )
                            : t(
                                "无法列出根目录；请点“刷新”重试",
                                "The root could not be listed; Refresh tries again"
                              )
                          : undefined
                    }
                    onChange={(event) => void upload(event)}
                  />
                </label>
                {uploading && <span className="hint">{t("正在上传…", "Uploading…")}</span>}
              </div>

            </div>
          </div>
        </section>
        <section className="files-editor-area" aria-label={t("文件工作区", "File workspace")}>
          {opening !== null && (
            <Skeleton
              label={t(`正在读取 ${displayFile(opening)}…`, `Reading ${displayFile(opening)}…`)}
              className="files-reading"
            >
              <Skeleton.Block height={96} />
              <Skeleton.Text lines={4} />
            </Skeleton>
          )}
          {fileError && <ErrorLine title={fileError.detail}>{fileError.text}</ErrorLine>}

          {open && (
            <section className="files-viewer">
              <header>
                <div className="files-file-heading">
                  <strong className="mono">{displayFile(open.path)}</strong>
                  {open.mode === "text" && dirty && (
                    <p className="hint" aria-live="polite">
                      {t("有未保存的更改。", "Unsaved changes.")}
                    </p>
                  )}
                </div>
                <div className="actions">
                  {open.mode === "text" && (
                    <button
                      type="button"
                      className="mini primary"
                      disabled={saving || opening !== null || offline || !dirty}
                      onClick={() => void save()}
                    >
                      {saving ? t("正在保存…", "Saving…") : t("保存", "Save")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="mini"
                    disabled={saving}
                    onClick={requestClose}
                  >
                    {t("关闭", "Close")}
                  </button>
                </div>
              </header>

              {open.mode === "text" && (
                <>
                  <label htmlFor="files-editor">{t("文本编辑器", "Text editor")}</label>
                  <textarea
                    id="files-editor"
                    className="files-editor"
                    rows={18}
                    value={open.text}
                    spellCheck={false}
                    disabled={saving || opening !== null || offline}
                    onChange={(event) => {
                      const text = event.target.value;
                      setOpen((current) =>
                        current && current.mode === "text" ? { ...current, text } : current
                      );
                    }}
                  />
                  <p className="hint">
                    {t(
                      "保存会调用 files.write，并用这段文本替换整个文件——机器不支持部分写入。文件上限为 1 MiB。",
                      "Saving calls files.write and replaces the whole file with this text — the machine has no partial write. The file is capped at 1 MiB."
                    )}
                  </p>
                  {/* Device-local only (the pane renders nothing without the bootstrapped
                      panel token) and workspace-root only (the endpoint's baselines are
                      keyed to that root); a console-served page never sees it. */}
                  {root === "workspace" && <FileDiffPane key={open.path} path={open.path} />}
                </>
              )}

              {open.mode === "refused" && (
                <>
                  <p className="hint">{open.sentence}</p>
                  <p className="hint">
                    {t(
                      "机器拒绝了 UTF-8 读取。这是文件本身的事实，不是本页的故障：以 base64 打开可以读取其字节，并以下载而不是文本框的形式提供。",
                      "The machine refused a UTF-8 read. That is a fact about the file, not a failure of this page: opening it as base64 reads its bytes and offers them as a download instead of a textarea."
                    )}
                  </p>
                  <div className="files-actions">
                    <button
                      type="button"
                      className="mini primary"
                      disabled={busy || offline}
                      onClick={() => void openBase64(open.path)}
                    >
                      {opening === open.path
                        ? t("读取中…", "Reading…")
                        : t("以 base64 打开", "Open as base64")}
                    </button>
                  </div>
                </>
              )}

              {open.mode === "too-large" && (
                <>
                  <p className="hint">
                    <strong>{t("文件太大，无法读取。", "Too large to read.")}</strong>{" "}
                    {open.sentence ??
                      (open.len === null
                        ? t(
                            "机器的读取上限为 1 MiB，此文件超过上限。",
                            "The machine's read cap is 1 MiB, and this file is larger than that."
                          )
                        : t(
                            `文件大小为 ${bytes(open.len)}；机器的读取上限为 1 MiB（1,048,576 字节）。`,
                            `The file is ${bytes(open.len)}; the machine's read cap is 1 MiB (1,048,576 bytes).`
                          ))}
                  </p>
                  <p className="hint">
                    {t(
                      "该上限同时适用于 UTF-8 和 base64 的 files.read，因此本页无法打开或下载此文件。",
                      "The cap applies to files.read in both UTF-8 and base64, so the page cannot open or download this file."
                    )}
                  </p>
                </>
              )}

              {open.mode === "base64" && (
                <>
                  <p className="hint">
                    {t(
                      `机器以 base64 返回了 ${bytes(base64Bytes(open.data))}。本页不编辑二进制文件；下载会以文件的原名保存完全一致的字节。`,
                      `The machine returned ${bytes(base64Bytes(open.data))} as base64. This page does not edit binary files; the download saves the exact bytes under the file's name.`
                    )}
                  </p>
                  <div className="files-actions">
                    <button
                      type="button"
                      className="mini primary"
                      onClick={() => {
                        try {
                          download(open.path, open.data);
                        } catch (cause) {
                          setFileError({
                            text: tr(
                              `无法解码文件 ${displayFile(open.path)} 以供下载。请重新打开它并重试下载。`,
                              `The file ${displayFile(open.path)} could not be decoded for download. Open it again and retry the download.`
                            ),
                            detail: message(cause)
                          });
                        }
                      }}
                    >
                      {t("下载", "Download")}
                    </button>
                  </div>
                </>
              )}
            </section>
          )}

          {!open && !opening && !fileError && (
            <div className="files-unselected">
              <span className="records-empty-mark" aria-hidden="true">▤</span>
              <h3>{t("文件工作区", "File workspace")}</h3>
              {/* THE LIST BESIDE THIS PANE IS THE ACTION: its file names are buttons and this
                  pane is the answer to pressing one. A Browse files button here would repeat
                  that list, so the sentence names the choice instead (copy-audit #19 kept as
                  PARTIAL). */}
              <p className="hint">
                {t(
                  "选择一个文件以读取其内容。不超过 1 MiB 的文本文件会在编辑器中打开。",
                  "Choose a file to read its contents. Text files up to 1 MiB open in the editor."
                )}
              </p>
            </div>
          )}
        </section>
      </div>

      {/* THE DISCARD IS A QUESTION, NOT A BUTTON THAT LOOKS LIKE ONE. `Modal` gives it the
          dialog role, Escape, the focus trap and focus restored to Close; the body names the
          file and the loss, and Cancel is the first control so focus starts on the way back. */}
      {closing && open && open.mode === "text" && (
        <Modal title={t("放弃未保存的更改？", "Discard unsaved changes?")} onClose={cancelDiscard}>
          <p>
            {t(
              "有未保存的更改：",
              "There are unsaved changes to "
            )}
            <span className="mono">{displayFile(open.path)}</span>
            {t(
              "。离开此草稿会丢弃这些更改，机器上的文件保留上次保存的字节。",
              ". Leaving this draft discards them, and the file on the machine keeps the bytes last saved."
            )}
          </p>
          <p className="hint">
            {t(
              "“保存”会保留编辑。“放弃更改”会不写入直接继续。",
              "Save keeps the edit. Discard changes continues without writing it."
            )}
          </p>
          <div className="modal-actions">
            <button type="button" onClick={cancelDiscard}>
              {t("取消", "Cancel")}
            </button>
            <button type="button" className="danger" onClick={confirmDiscard}>
              {t("放弃更改", "Discard changes")}
            </button>
          </div>
        </Modal>
      )}

      {/* A same-name upload is a replacement of the operator's file, so it is asked for, never
          silent. Cancel is first: Enter and the initial focus go to the way back. */}
      {pendingUpload !== null && (
        <Modal title={t("覆盖同名文件？", "Overwrite this file?")} onClose={cancelOverwrite}>
          <p>
            {t("这个文件夹里已经有 ", "A file named ")}
            <span className="mono">{displayFile(pendingUpload.path)}</span>
            {t(
              "。上传会用新文件替换机器上的现有内容；替换后不能从本页恢复。",
              " already exists here. Uploading replaces the existing content on the machine; it cannot be undone from this page."
            )}
          </p>
          <p className="hint">
            {t(
              "如果要保留现有文件，请先取消，把要上传的文件改名后再选择。",
              "To keep the existing file, cancel first, rename the file you want to upload, then choose it again."
            )}
          </p>
          <div className="modal-actions">
            <button type="button" onClick={cancelOverwrite}>
              {t("取消", "Cancel")}
            </button>
            <button type="button" className="danger" onClick={confirmOverwrite}>
              {t("覆盖上传", "Overwrite and upload")}
            </button>
          </div>
        </Modal>
      )}

      <details className="limits">
        <summary>{t("限制", "Limits")}</summary>
        <p className="hint">
          {t(
            "路径相对于机器的文件根目录。大文件夹会分页读取，最多显示 5000 个条目；超过这个数量时页面会说明并指向终端。如果 UTF-8 读取因文件不是文本而被拒绝，可以改用 base64 打开。1 MiB 的读取上限同样适用于 base64，因此超限文件无法打开或下载。保存会替换整个文件；上传同名文件前会先确认，确认后才替换。两者上限均为 1 MiB。机器没有删除或重命名工具，所以本页也不提供这两项操作。",
            "Paths are relative to the machine's files root. Large folders are read page by page and the page lists up to 5000 entries; past that it says so and points to the terminal. A UTF-8 read that refuses because the file is not text can be opened as base64. The 1 MiB read cap applies to base64 too, so an over-cap file cannot be opened or downloaded. Saving replaces the whole file; an upload asks before replacing a file of the same name. Both are capped at 1 MiB. The machine has no delete or rename tool, so this page offers neither."
          )}
        </p>
      </details>
    </div>
  );
}

/// A child path: the directory being shown plus one name. Every caller passes a single component —
/// a listed entry, a validated new folder name, or a validated upload basename — so no `..` is ever
/// built here; the parent row computes its target from the current string instead.
function childPath(parent: string, name: string): string {
  return parent === "" ? name : parent + "/" + name;
}

/// Why a name cannot be one path component, or null when it can. The device would refuse a bad path
/// anyway; rejecting it here keeps the page's invariant — only the current directory plus one listed
/// or validated component is sent — and replaces a device refusal with the page's own sentence.
type Tr = (zh: string, en: string) => string;
const EN: Tr = (_zh, en) => en;

function readingRoot(): string {
  return tr("正在读取这台电脑的文件根目录…", "Reading the machine's files root…");
}

function kindLabel(kind: Kind, t: Tr): string {
  return kind === "directory"
    ? t("文件夹", "directory")
    : kind === "file"
      ? t("文件", "file")
      : t("其他", "other");
}

function nameProblem(name: string, tr: Tr = EN): string | null {
  if (name === "") return tr("名称为空", "the name is empty");
  if (name === "." || name === "..") {
    return tr(`“${name}”是相对路径，不是名称`, `“${name}” is a relative path, not a name`);
  }
  if (name.includes("/") || name.includes("\\")) {
    return tr("名称不能包含路径分隔符", "a name cannot contain a path separator");
  }
  return null;
}

/// The parent directory of a path, or null at the root — computed, never sent as a `..` component.
function parentOf(path: string): string | null {
  if (path === "") return null;
  const cut = path.lastIndexOf("/");
  return cut < 0 ? "" : path.slice(0, cut);
}

/// The last component of a path; a download uses it as the file's name.
function baseName(path: string): string {
  const cut = path.lastIndexOf("/");
  return cut < 0 ? path : path.slice(cut + 1);
}

/// The breadcrumb's segments, each with the absolute path clicking it lists. The root's label is
/// the page's word for `""`, which is what `files.list` calls the root.
function crumbs(path: string): { name: string; path: string }[] {
  const trail = [{ name: "root", path: "" }];
  if (path === "") return trail;
  let prefix = "";
  for (const part of path.split("/")) {
    prefix = prefix === "" ? part : prefix + "/" + part;
    trail.push({ name: part, path: prefix });
  }
  return trail;
}

/// The `files.read` refusal that is a fact about the bytes: the file is not UTF-8 text, and the
/// device names `base64` as the encoding to ask for.
function isFileRefusal(sentence: string): boolean {
  return sentence.includes("not UTF-8 text");
}

/// The 1 MiB cap is a separate refusal: it applies to both encodings, so a base64 retry cannot help.
function isTooLargeRefusal(sentence: string): boolean {
  return sentence.includes("the cap is");
}

/// A path as the page shows it: the root is a word, everything else is rooted with `/`.
function displayPath(path: string, tr: Tr = EN): string {
  return path === "" ? tr("文件根目录", "the files root") : displayFile(path);
}

function displayFile(path: string): string {
  return "/" + path;
}

/// The order a directory is read in: folders, then files, then the entries with no opener.
const KIND_ORDER: Record<Kind, number> = { directory: 0, file: 1, other: 2 };

/// One monochrome marker per entry kind, before the name. The glyph is decorative (`aria-hidden`)
/// so the row button's accessible name stays exactly the entry name, slash included for folders.
const KIND_GLYPH: Record<Kind, string> = { directory: "▸", file: "▤", other: "·" };

function entryOrder(left: Entry, right: Entry): number {
  return KIND_ORDER[left.kind] - KIND_ORDER[right.kind] || left.name.localeCompare(right.name);
}

function listNote(rows: Entry[], tr: Tr = EN): string {
  if (rows.length === 0) {
    // THE CONTROLS ARE BELOW THIS SENTENCE, and the sentence used to say "above": it named a
    // direction the page does not have. Naming the two controls is true at every width.
    // NO SECOND BUTTON: the add form is the next block of this same section ("Add to this
    // folder"), not a menu or another page, so a button in the note would draw the same two
    // controls twice (copy-audit #18 kept as PARTIAL, per the Lead's ruling).
    return tr(
      "此文件夹为空。使用“新建文件夹”或“上传文件”添加内容。",
      "This folder is empty. Use New folder or Upload a file to add something."
    );
  }
  const folders = rows.filter((entry) => entry.kind === "directory").length;
  const files = rows.filter((entry) => entry.kind === "file").length;
  const others = rows.length - folders - files;
  const counts: string[] = [];
  if (folders > 0) {
    counts.push(
      folders === 1
        ? tr("1 个文件夹", "1 folder")
        : tr(`${folders} 个文件夹`, `${folders} folders`)
    );
  }
  if (files > 0) {
    counts.push(files === 1 ? tr("1 个文件", "1 file") : tr(`${files} 个文件`, `${files} files`));
  }
  if (others > 0) {
    counts.push(
      others === 1
        ? tr("1 个其他条目", "1 other entry")
        : tr(`${others} 个其他条目`, `${others} other entries`)
    );
  }
  return tr(
    `${rows.length} 个条目：${counts.join("，")}。`,
    `${rows.length} ${rows.length === 1 ? "entry" : "entries"}: ${counts.join(", ")}.`
  );
}

/// A textarea's API value uses LF; a CRLF file must not start out looking edited.
function normalizeNewlines(text: string): string {
  return text.replace(/\r\n?/g, "\n");
}

/// "0 B", "812 B", "4.2 KB", "1.0 MB" — the device reports bytes, so the row does too.
function bytes(count: number): string {
  if (count < 1024) return `${count} B`;
  if (count < 1024 * 1024) return `${(count / 1024).toFixed(1)} KB`;
  return `${(count / (1024 * 1024)).toFixed(1)} MB`;
}

/// The length of base64 without decoding it: four characters carry three bytes, minus padding.
function base64Bytes(data: string): number {
  const padding = data.endsWith("==") ? 2 : data.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((data.length * 3) / 4) - padding);
}

/// Read a chosen file as a data URL and return only its base64 payload, which is what `files.write`
/// takes with `encoding: "base64"` — the browser never has to build a binary string for `btoa`.
function readAsBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () =>
      reject(reader.error ?? new Error("the browser could not read the file"));
    reader.onload = () => {
      const result = reader.result;
      if (typeof result !== "string") {
        reject(new Error("the browser returned no data URL"));
        return;
      }
      const comma = result.indexOf(",");
      if (comma < 0) {
        reject(new Error("the browser returned no base64 payload"));
        return;
      }
      resolve(result.slice(comma + 1));
    };
    reader.readAsDataURL(file);
  });
}

/// Save the base64 bytes as a file: decode to a typed array and hand it to the console's one
/// download helper, which builds the Blob and clicks the temporary link.
function download(path: string, data: string) {
  const binary = atob(data);
  const decoded = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    decoded[index] = binary.charCodeAt(index);
  }
  downloadFile(baseName(path), decoded, "application/octet-stream");
}
