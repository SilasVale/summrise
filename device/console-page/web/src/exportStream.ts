/**
 * One export body, read as it arrives instead of buffered whole.
 *
 * The console serves a chosen range as one JSON Lines answer (`GET /audit/export`). The page used
 * to read it with `response.text()`: one promise that resolves only when the last byte is in, with
 * no way to say how far it got, no way to stop it, and a failure that could not distinguish "the
 * console refused" from "the transfer died after 12,000 lines".
 *
 * This reader is the same bytes, consumed page by page:
 *
 * - **Progress** is the page's own measurement: complete lines and transferred bytes so far.
 * - **Cancellation** is the caller's `AbortSignal`. A cancelled read is not a failure and is
 *   reported as its own type, so the surface can stay silent about it.
 * - **A failure says how far it got.** The partial file is not returned: a truncated NDJSON body
 *   under the range's filename would look like a complete history.
 * - **No line is dropped, duplicated or reordered.** There is exactly one scan of the range and one
 *   byte stream: the position in that stream is the cursor, so a page boundary can only ever split
 *   a line's bytes (joined back), never a line's identity. Nothing is de-duplicated or sorted here;
 *   the server's order is the file's order.
 *
 * Memory is bounded by the sealed parts (one per `partBytes` of decoded text) rather than by one
 * string for the whole answer: a part is a `Blob` the browser may keep off the JS heap, and the
 * final file is a `Blob` of parts, not a concatenation.
 */

/** How much of one export has been read: complete lines, and transferred bytes. */
export type ExportProgress = { lines: number; bytes: number };

/** What one read produced: the file's bytes as a Blob, and the totals progress ended at. */
export type ExportRead = { body: Blob; lines: number; bytes: number };

export type ExportReadOptions = {
  /** The operator's cancellation. Aborting is reported as {@link ExportCancelled}. */
  signal?: AbortSignal;
  /** Called after each page with the running totals. */
  onProgress?: (progress: ExportProgress) => void;
  /** Decoded text held before it is sealed into one Blob part. Defaults to 1 MiB. */
  partBytes?: number;
};

/** The operator cancelled the export: a choice, not an error the page should announce. */
export class ExportCancelled extends Error {
  /** What the transport rejected with, kept for a log; ES2020's `Error` has no cause. */
  readonly cause?: unknown;

  constructor(options: { cause?: unknown } = {}) {
    super("the export was cancelled");
    this.name = "ExportCancelled";
    this.cause = options.cause;
  }
}

/** The body failed after `linesRead` complete lines; nothing partial is kept. */
export class ExportInterrupted extends Error {
  readonly linesRead: number;
  readonly bytesRead: number;
  readonly cause?: unknown;

  constructor(linesRead: number, bytesRead: number, options: { cause?: unknown } = {}) {
    super(`the export stopped after ${linesRead} ${linesRead === 1 ? "line" : "lines"}`);
    this.name = "ExportInterrupted";
    this.linesRead = linesRead;
    this.bytesRead = bytesRead;
    this.cause = options.cause;
  }
}

const DEFAULT_PART_BYTES = 1024 * 1024;

/**
 * Read one NDJSON response body to its end.
 *
 * Throws {@link ExportCancelled} when `signal` aborts, {@link ExportInterrupted} when the body
 * errors. A body that ends normally resolves even if it is empty.
 */
export async function readExport(
  body: ReadableStream<Uint8Array>,
  options: ExportReadOptions = {}
): Promise<ExportRead> {
  const { signal, onProgress, partBytes = DEFAULT_PART_BYTES } = options;
  const reader = body.getReader();
  const decoder = new TextDecoder();
  const parts: BlobPart[] = [];
  let pending: string[] = [];
  let pendingBytes = 0;
  let lines = 0;
  let bytes = 0;
  // Whether the decoded text so far ends a line. A final unterminated line is still a line.
  let endsLine = true;
  let aborted = false;
  const onAbort = () => {
    aborted = true;
    void reader.cancel().catch(() => {});
  };
  signal?.addEventListener("abort", onAbort, { once: true });

  const seal = () => {
    if (pending.length === 0) return;
    parts.push(new Blob(pending));
    pending = [];
    pendingBytes = 0;
  };

  try {
    for (;;) {
      if (aborted) throw new ExportCancelled();
      let page: ReadableStreamReadResult<Uint8Array>;
      try {
        page = await reader.read();
      } catch (cause) {
        if (aborted) throw new ExportCancelled({ cause });
        throw new ExportInterrupted(lines, bytes, { cause });
      }
      if (aborted) throw new ExportCancelled();
      if (page.done) break;
      const chunk = page.value;
      bytes += chunk.byteLength;
      const text = decoder.decode(chunk, { stream: true });
      if (text !== "") {
        let at = text.indexOf("\n");
        while (at !== -1) {
          lines += 1;
          at = text.indexOf("\n", at + 1);
        }
        pending.push(text);
        pendingBytes += text.length;
        endsLine = text.endsWith("\n");
        if (pendingBytes >= partBytes) seal();
      }
      onProgress?.({ lines, bytes });
    }
    const tail = decoder.decode();
    if (tail !== "") {
      pending.push(tail);
      endsLine = tail.endsWith("\n");
    }
    if (!endsLine) lines += 1;
    seal();
    return { body: new Blob(parts), lines, bytes };
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}
