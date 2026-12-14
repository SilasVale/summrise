// One read of `/installer`, shared by Home's strip and the Machine tab's update card. Three states
// are the point of the hook (`reading`, `read`, `failed`), and the race is the one a retry creates:
// an answer from an older attempt must never overwrite a newer one.
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, type Installer } from "./api";
import { useInstaller } from "./useInstaller";

vi.mock("./api", () => ({ api: { installer: vi.fn() } }));

const installer = vi.mocked(api.installer);

const file: Installer = {
  available: true,
  filename: "SummriseSetup-2.0.1.exe",
  version: "2.0.1",
  size_bytes: 1024,
  sha256: "abc"
};

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void; reject: (cause: unknown) => void } {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  installer.mockReset();
});

describe("useInstaller", () => {
  it("starts reading and lands on the installer", async () => {
    installer.mockResolvedValue(file);
    const { result } = renderHook(() => useInstaller());
    expect(result.current.state).toBe("reading");
    await waitFor(() => expect(result.current.state).toBe("read"));
    expect(result.current).toMatchObject({ state: "read", installer: file });
    expect(installer).toHaveBeenCalledTimes(1);
  });

  it("names a failed read instead of hiding it as 'nothing to show'", async () => {
    installer.mockRejectedValue(new Error("500"));
    const { result } = renderHook(() => useInstaller());
    await waitFor(() => expect(result.current.state).toBe("failed"));
  });

  it("retry asks again and lands on the second answer", async () => {
    installer.mockRejectedValueOnce(new Error("500")).mockResolvedValueOnce(file);
    const { result } = renderHook(() => useInstaller());
    await waitFor(() => expect(result.current.state).toBe("failed"));

    act(() => result.current.retry());
    await waitFor(() => expect(result.current.state).toBe("read"));
    expect(result.current).toMatchObject({ state: "read", installer: file });
    expect(installer).toHaveBeenCalledTimes(2);
  });

  it("a stale attempt cannot overwrite the answer a retry already landed", async () => {
    const first = deferred<Installer>();
    const second = deferred<Installer>();
    installer.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const { result } = renderHook(() => useInstaller());

    act(() => result.current.retry());
    expect(installer).toHaveBeenCalledTimes(2);

    const newer: Installer = { available: false };
    await act(async () => {
      second.resolve(newer);
    });
    expect(result.current).toMatchObject({ state: "read", installer: newer });

    await act(async () => {
      first.resolve(file);
    });
    expect(result.current).toMatchObject({ state: "read", installer: newer });
  });

  it("does not answer after unmount", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const pending = deferred<Installer>();
    installer.mockReturnValueOnce(pending.promise);
    const { unmount } = renderHook(() => useInstaller());
    unmount();
    await act(async () => {
      pending.resolve(file);
    });
    expect(error).not.toHaveBeenCalled();
  });
});
