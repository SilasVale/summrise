// The batcher is the only thing between xterm's per-keystroke `onData` and an MCP call, and its
// contract is ordering: the shell must never see two writes swapped, and never two on the wire at
// once. These tests resolve the sends by hand, so the concurrency is the test's decision rather
// than the scheduler's.
import { describe, expect, it, vi } from "vitest";
import { createTerminalWriteBatcher } from "./terminalWriteBatcher";

function deferred(): { promise: Promise<void>; resolve: () => void; reject: (cause: unknown) => void } {
  let resolve!: () => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Let every queued promise run: a send and its `finally` are a chain of microtasks. */
async function tick(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("terminal write batcher", () => {
  it("sends the first chunk at once and merges what arrives while it is on the wire", async () => {
    const gate = deferred();
    const send = vi.fn((_data: string) => gate.promise);
    const batcher = createTerminalWriteBatcher(send, () => {});

    batcher.push("ec");
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenLastCalledWith("ec");

    batcher.push("ho");
    batcher.push(" one");
    expect(send).toHaveBeenCalledTimes(1);

    gate.resolve();
    await tick();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith("ho one");
  });

  it("never has two writes on the wire and keeps their order", async () => {
    const gates = [deferred(), deferred(), deferred()];
    let next = 0;
    let active = 0;
    let mostActive = 0;
    const send = vi.fn(async (_data: string) => {
      const gate = gates[next++];
      active += 1;
      mostActive = Math.max(mostActive, active);
      try {
        await gate.promise;
      } finally {
        active -= 1;
      }
    });
    const batcher = createTerminalWriteBatcher(send, () => {});

    batcher.push("one");
    batcher.push("tw");
    batcher.push("o");
    expect(send).toHaveBeenCalledTimes(1);

    gates[0].resolve();
    await tick();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith("two");

    gates[1].resolve();
    await tick();
    batcher.push("three");
    expect(send).toHaveBeenLastCalledWith("three");

    gates[2].resolve();
    await tick();
    expect(mostActive).toBe(1);
  });

  it("flush waits for the write on the wire and then sends what queued behind it", async () => {
    const first = deferred();
    const sent: string[] = [];
    const send = vi.fn((data: string) => {
      sent.push(data);
      return sent.length === 1 ? first.promise : Promise.resolve();
    });
    const batcher = createTerminalWriteBatcher(send, () => {});

    batcher.push("a");
    batcher.push("b");
    let flushed = false;
    const done = batcher.flush().then(() => {
      flushed = true;
    });
    await tick();
    expect(flushed).toBe(false);
    expect(sent).toEqual(["a"]);

    first.resolve();
    await done;
    expect(sent).toEqual(["a", "b"]);
  });

  it("flush with nothing buffered resolves without a write", async () => {
    const send = vi.fn((_data: string) => Promise.resolve());
    const batcher = createTerminalWriteBatcher(send, () => {});
    await batcher.flush();
    expect(send).not.toHaveBeenCalled();
  });

  it("sends a pasted chunk as one write", () => {
    const send = vi.fn((_data: string) => Promise.resolve());
    const batcher = createTerminalWriteBatcher(send, () => {});
    batcher.push("line one\nline two\n");
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledWith("line one\nline two\n");
  });

  it("reports a failed write once and keeps sending afterwards", async () => {
    const cause = new Error("the link dropped");
    const send = vi.fn((_data: string): Promise<void> => Promise.reject(cause));
    const onError = vi.fn();
    const batcher = createTerminalWriteBatcher(send, onError);

    batcher.push("a");
    await tick();
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(cause);

    send.mockImplementation(() => Promise.resolve());
    batcher.push("b");
    await tick();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith("b");
  });

  it("cancel drops the buffer and silences the write already on the wire", async () => {
    const gate = deferred();
    const send = vi.fn((_data: string) => gate.promise);
    const onError = vi.fn();
    const batcher = createTerminalWriteBatcher(send, onError);

    batcher.push("a");
    batcher.push("b");
    batcher.cancel();
    gate.reject(new Error("closed"));
    await tick();
    expect(send).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();

    batcher.push("c");
    expect(send).toHaveBeenCalledTimes(1);
  });
});
