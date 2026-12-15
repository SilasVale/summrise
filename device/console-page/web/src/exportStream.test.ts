// The export response is one NDJSON body read as it arrives. These tests are about the two
// properties the reader must not lose: every served line reaches the file exactly once (no page
// boundary may drop, duplicate or reorder one), and a read that stops early says where it stopped.
import { describe, expect, it } from "vitest";
import {
  ExportCancelled,
  ExportInterrupted,
  readExport,
  type ExportProgress
} from "./exportStream";

const encoder = new TextEncoder();

/** A response body that serves `chunks` in order and then ends. */
function streamOf(chunks: (string | Uint8Array)[]): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(typeof chunk === "string" ? encoder.encode(chunk) : chunk);
      }
      controller.close();
    }
  });
}

/** A body the test drives: push, end, fail, and whether the reader let go of it. */
function controlled() {
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  let cancelled = false;
  const body = new ReadableStream<Uint8Array>({
    start(inner) {
      controller = inner;
    },
    cancel() {
      cancelled = true;
    }
  });
  return {
    body,
    push(text: string) {
      controller.enqueue(encoder.encode(text));
    },
    end() {
      controller.close();
    },
    fail(reason: Error) {
      controller.error(reason);
    },
    cancelled: () => cancelled
  };
}

describe("readExport", () => {
  it("reads an empty answer as an empty file, not a failure", async () => {
    const read = await readExport(streamOf([]));
    expect(read.lines).toBe(0);
    expect(read.bytes).toBe(0);
    expect(await read.body.text()).toBe("");
  });

  it("counts one page of complete lines exactly once", async () => {
    const text = '{"ts_ms":1,"kind":"mcp"}\n{"ts_ms":2,"kind":"mcp"}\n';
    const read = await readExport(streamOf([text]));
    expect(read.lines).toBe(2);
    expect(read.bytes).toBe(encoder.encode(text).byteLength);
    expect(await read.body.text()).toBe(text);
  });

  it("keeps a line whole when the page boundary splits it", async () => {
    // The transport cuts wherever it likes; the reader must not count a half line as one, nor
    // lose the halves it joined.
    const read = await readExport(
      streamOf(['{"ts_ms":1,', '"kind":"mcp"}\n{"ts_ms":2}\n'])
    );
    expect(read.lines).toBe(2);
    expect(await read.body.text()).toBe('{"ts_ms":1,"kind":"mcp"}\n{"ts_ms":2}\n');
  });

  it("decodes a character split across pages", async () => {
    const bytes = encoder.encode("中文\n");
    // The first page ends in the middle of the three-byte character.
    const read = await readExport(streamOf([bytes.slice(0, 4), bytes.slice(4)]));
    expect(read.lines).toBe(1);
    expect(await read.body.text()).toBe("中文\n");
  });

  it("preserves repeated and out-of-order moments in the served order", async () => {
    // The export is the server's chronological order. Two lines at one moment, and a moment
    // that goes backwards, are the server's order to keep: the reader is not a sorter or a
    // de-duplicator, and a page boundary between them must change nothing.
    const text = '{"ts_ms":5}\n{"ts_ms":3}\n{"ts_ms":5}\n{"ts_ms":9}\n{"ts_ms":5}\n';
    const read = await readExport(streamOf([text.slice(0, 20), text.slice(20)]));
    expect(read.lines).toBe(5);
    expect((await read.body.text()).trimEnd().split("\n")).toEqual([
      '{"ts_ms":5}',
      '{"ts_ms":3}',
      '{"ts_ms":5}',
      '{"ts_ms":9}',
      '{"ts_ms":5}'
    ]);
  });

  it("counts a last line that the server did not terminate", async () => {
    const read = await readExport(streamOf(["a\nb"]));
    expect(read.lines).toBe(2);
    expect(await read.body.text()).toBe("a\nb");
  });

  it("reports progress as it reads, ending at the file's totals", async () => {
    const seen: ExportProgress[] = [];
    const read = await readExport(streamOf(["a\nb\n", "c\n", "d\ne\nf\n"]), {
      onProgress: (progress) => seen.push(progress)
    });
    expect(seen.map((progress) => progress.lines)).toEqual([2, 3, 6]);
    // Bytes are the transfer's own count, cumulative and never the decoded string's length.
    expect(seen.map((progress) => progress.bytes)).toEqual([4, 6, 12]);
    expect(seen.at(-1)).toEqual({ lines: read.lines, bytes: read.bytes });
  });

  it("stops when the operator cancels, and calls that a cancellation", async () => {
    const abort = new AbortController();
    const page = controlled();
    const seen: ExportProgress[] = [];
    let firstPage!: () => void;
    const onePage = new Promise<void>((resolve) => {
      firstPage = resolve;
    });
    const reading = readExport(page.body, {
      signal: abort.signal,
      onProgress: (progress) => {
        seen.push(progress);
        firstPage();
      }
    });
    page.push("a\nb\n");
    await onePage;
    abort.abort();

    await expect(reading).rejects.toBeInstanceOf(ExportCancelled);
    expect(seen.at(-1)).toEqual({ lines: 2, bytes: 4 });
    expect(page.cancelled(), "a cancelled read lets go of the body").toBe(true);
  });

  it("says how far it got when the body fails mid-read", async () => {
    const page = controlled();
    let firstPage!: () => void;
    const onePage = new Promise<void>((resolve) => {
      firstPage = resolve;
    });
    const reading = readExport(page.body, {
      onProgress: () => firstPage()
    });
    page.push("a\nb\n");
    await onePage;
    page.fail(new Error("the connection dropped"));

    const failure = await reading.catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(ExportInterrupted);
    expect((failure as ExportInterrupted).linesRead).toBe(2);
    expect((failure as ExportInterrupted).bytesRead).toBe(4);
    expect((failure as ExportInterrupted).message).toContain("2 lines");
  });
});
